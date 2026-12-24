//! Draws the work that a layer does on the pixels under it.

use std::cell::Cell;

use super::{ClipBounds, Target, row_runs::RoundedFill};
use crate::{
    backdrop::{BackdropDraw, BackdropWork},
    pixel::Pixel,
    rounded_box::RoundedBox,
};

// `under_corners` holds the bytes that the corners around keep. Out of line:
// most frames have no such work.
#[inline(never)]
pub(super) fn draw_backdrop<P: Pixel>(
    target: &mut Target<'_, P>,
    draw: &BackdropDraw,
    under_corners: &Cell<Vec<u8>>,
) {
    if let BackdropWork::Blur { .. } = draw.work {
        P::blur_backdrop(target, draw);
        return;
    }
    let Some(bounds) = draw.bounds(target.window()) else {
        return;
    };
    let shape = draw.shape();
    let runs = outside(&shape, bounds);
    let mut kept = under_corners.take();
    if draw.work == BackdropWork::KeepOutside {
        for (y, start, end) in runs {
            kept.extend_from_slice(bytemuck::cast_slice(target.row(y, start, end)));
        }
    } else {
        // The corners within have put theirs back: the last bytes are those
        // of these corners.
        for (y, start, end) in runs.rev() {
            let row: &mut [u8] = bytemuck::cast_slice_mut(target.row(y, start, end));
            let left = kept.len() - row.len();
            row.copy_from_slice(&kept[left..]);
            kept.truncate(left);
        }
    }
    under_corners.set(kept);
}

// Clears the pixels of `target` that the corners of `shape` leave out.
pub(crate) fn clear_outside<P: Pixel>(target: &mut Target<'_, P>, shape: &RoundedBox, clear: P) {
    for (y, start, end) in outside(shape, target.window()) {
        P::fill(target.row(y, start, end), clear);
    }
}

// The runs `y`, `start..end` of the pixels of `bounds` whose centres lie
// outside `shape`, two for each row, some of them empty.
fn outside(
    shape: &RoundedBox,
    bounds: ClipBounds,
) -> impl DoubleEndedIterator<Item = (i32, i32, i32)> {
    let fill = RoundedFill::new(shape.rect, &shape.radii);
    (bounds.min_y..bounds.max_y).flat_map(move |y| {
        let (start, end) = fill.run(y as f32 + 0.5, bounds.min_x, bounds.max_x);
        // Without a pixel inside, the first run takes the whole row.
        let start = if start < end { start } else { bounds.max_x };
        [(y, bounds.min_x, start), (y, end.max(start), bounds.max_x)]
    })
}
