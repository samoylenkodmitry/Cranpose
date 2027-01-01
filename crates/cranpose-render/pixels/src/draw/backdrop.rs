//! Draws the work that a layer does on the pixels under it.

use std::cell::Cell;

use super::{ClipBounds, Target, fill_rows::FillRows};
use crate::{
    backdrop::{BackdropDraw, BackdropWork},
    pixel::Pixel,
    rounded_box::RoundedBox,
};

// `under_corners` holds the pixels that the corners around keep. Out of line:
// most frames have no such work.
#[inline(never)]
pub(super) fn draw_backdrop<P: Pixel>(
    target: &mut Target<'_, P>,
    draw: &BackdropDraw,
    under_corners: &Cell<Vec<u16>>,
) {
    if let BackdropWork::Blur { .. } = draw.work {
        P::blur_backdrop(target, draw);
        return;
    }
    let Some(bounds) = draw.bounds(target.window()) else {
        return;
    };
    let corners = Corners::new(&draw.shape(), bounds);
    let units = size_of::<P>() / size_of::<u16>();
    let mut kept = under_corners.take();
    if draw.work == BackdropWork::KeepOutside {
        for y in bounds.min_y..bounds.max_y {
            for (start, end) in corners.beside(y) {
                let row = target.row(y, start, end);
                let held = kept.len();
                kept.resize(held + units * row.len(), 0);
                bytemuck::cast_slice_mut(&mut kept[held..]).copy_from_slice(row);
            }
        }
    } else {
        // The corners within have put theirs back: the last pixels are those
        // of these corners.
        for y in (bounds.min_y..bounds.max_y).rev() {
            let [left, right] = corners.beside(y);
            let count = columns(left) + columns(right);
            let held = kept.len() - units * count;
            corners.put_back(target, y, bytemuck::cast_slice_mut(&mut kept[held..]));
            kept.truncate(held);
        }
    }
    under_corners.set(kept);
}

// Clears what the corners of `shape` cut from the pixels of `target`.
pub(crate) fn clear_outside<P: Pixel>(target: &mut Target<'_, P>, shape: &RoundedBox, clear: P) {
    let bounds = target.window();
    let corners = Corners::new(shape, bounds);
    let mut row = vec![clear; columns((bounds.min_x, bounds.max_x))];
    for y in bounds.min_y..bounds.max_y {
        row.fill(clear);
        corners.put_back(target, y, &mut row);
    }
}

// How many pixels lie from the first column of a run to the one past its end.
fn columns((start, end): (i32, i32)) -> usize {
    (end - start).cast_unsigned() as usize
}

// The pixels of `bounds` that a round box does not cover whole.
struct Corners {
    bounds: ClipBounds,
    fill: FillRows,
}

impl Corners {
    fn new(shape: &RoundedBox, bounds: ClipBounds) -> Self {
        Self {
            bounds,
            fill: FillRows::of_rounded(shape.rect, &shape.radii, bounds),
        }
    }

    // The runs of a row before and after the pixels that the box covers whole.
    // Without such a pixel the first run takes the whole row.
    fn beside(&self, y: i32) -> [(i32, i32); 2] {
        let ClipBounds { min_x, max_x, .. } = self.bounds;
        let covered = self.fill.bounds;
        let (start, end) = if y >= covered.min_y && y < covered.max_y {
            self.fill.run(y)
        } else {
            (max_x, max_x)
        };
        if start < end {
            [(min_x, start), (end, max_x)]
        } else {
            [(min_x, max_x), (max_x, max_x)]
        }
    }

    // Puts `under`, the pixels of both runs of a row, over what the corners cut
    // there. A pixel that an arc crosses keeps its share of what it shows.
    fn put_back<P: Pixel>(&self, target: &mut Target<'_, P>, y: i32, under: &mut [P]) {
        let [left, right] = self.beside(y);
        let before = columns(left);
        let covered = self.fill.bounds;
        if y >= covered.min_y
            && y < covered.max_y
            && let Some(row) = self.fill.cut_row(y)
        {
            let shown = target.row(y, covered.min_x, covered.max_x);
            row.paint_cuts(shown, |x, shown, share| {
                let place = if x < left.1 {
                    columns((left.0, x))
                } else {
                    before + columns((right.0, x))
                };
                under[place] = shown.mix(under[place], share);
            });
        }
        target
            .row(y, left.0, left.1)
            .copy_from_slice(&under[..before]);
        let after = &under[before..][..columns(right)];
        target.row(y, right.0, right.1).copy_from_slice(after);
    }
}
