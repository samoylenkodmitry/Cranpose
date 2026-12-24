//! Draws an item that round corners cut: the pixels outside them keep what
//! lay there before the item.

use super::{ClipBounds, RenderItem, Target, row_runs::RoundedFill};
use crate::{pixel::Pixel, round_clip::RoundClip, scene::RasterScene};

// The corners that cut an item, and the pixels it may change.
pub(super) struct RoundCut<'a> {
    corners: &'a RoundClip,
    bounds: ClipBounds,
}

// Keeps the pixels of `target` that `corners` leave out of `item`; `None` when
// they leave out none. Out of line, as `put_back` is: most frames have no round
// clip.
#[inline(never)]
pub(super) fn keep_outside<'a, P: Pixel>(
    target: &mut Target<'_, P>,
    corners: &'a RoundClip,
    scene: &RasterScene,
    item: RenderItem,
) -> Option<RoundCut<'a>> {
    let bounds = scene.item_bounds(item, target.window())?;
    if !corners.cuts(bounds) {
        return None;
    }
    let mut kept = std::mem::take(&mut target.kept);
    kept.clear();
    visit_outside(corners, bounds, |y, start, end| {
        kept.extend_from_slice(target.row(y, start, end));
    });
    target.kept = kept;
    Some(RoundCut { corners, bounds })
}

// Puts back the pixels kept for `cut` after its item drew.
#[inline(never)]
pub(super) fn put_back<P: Pixel>(target: &mut Target<'_, P>, cut: RoundCut<'_>) {
    let kept = std::mem::take(&mut target.kept);
    let mut left = kept.as_slice();
    visit_outside(cut.corners, cut.bounds, |y, start, end| {
        let row = target.row(y, start, end);
        let (before, rest) = left.split_at(row.len());
        row.copy_from_slice(before);
        left = rest;
    });
    target.kept = kept;
}

// Clears the pixels of `target` that `round_clip` leaves out.
pub(crate) fn clear_outside<P: Pixel>(
    target: &mut Target<'_, P>,
    round_clip: &RoundClip,
    clear: P,
) {
    visit_outside(round_clip, target.window(), |y, start, end| {
        P::fill(target.row(y, start, end), clear);
    });
}

// The runs `start..end` of each row `y` of `bounds` whose pixels lie outside
// the corners. A pixel outside two of the boxes comes twice.
fn visit_outside(round_clip: &RoundClip, bounds: ClipBounds, mut visit: impl FnMut(i32, i32, i32)) {
    for shape in round_clip.shapes() {
        let fill = RoundedFill::new(shape.rect, &shape.radii);
        for y in bounds.min_y..bounds.max_y {
            let (start, end) = fill.run(y as f32 + 0.5, bounds.min_x, bounds.max_x);
            if end <= start {
                visit(y, bounds.min_x, bounds.max_x);
                continue;
            }
            if start > bounds.min_x {
                visit(y, bounds.min_x, start);
            }
            if end < bounds.max_x {
                visit(y, end, bounds.max_x);
            }
        }
    }
}
