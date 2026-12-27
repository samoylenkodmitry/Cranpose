// The coverage masks that hold a path which slices do not cover: over which
// rect they lie and how fine they are.

use crate::{CommandRecorder, Rect, Size, vector_path_mask::VECTOR_PATH_SUPERSAMPLE};

// The most pixels a side of one mask, an image.
const MASK_PIXELS: f32 = 4096.0;

// The logical pixels that side holds in a mask of the usual fineness.
const MASK_SIDE: f32 = MASK_PIXELS / VECTOR_PATH_SUPERSAMPLE;

// The most that masks of the usual fineness cover: an area of four images, and
// a length of 64.
const MOST_AREA: f32 = 4.0 * MASK_SIDE * MASK_SIDE;
const MOST_LENGTH: f32 = 64.0 * MASK_SIDE;

pub(crate) struct MaskTiles {
    rect: Rect,
    // The logical pixels one mask holds.
    tile: Size,
}

impl MaskTiles {
    // The masks of a path with these bounds, drawn next into `recording`. They
    // cover the bounds out to whole pixels and one pixel more each way, so the
    // anti-aliased edge fits. Where that is more than `MOST_AREA` or
    // `MOST_LENGTH`, they cover the part near the scope alone: a far coordinate
    // would take masks without end.
    pub(crate) fn over(bounds: Rect, recording: &CommandRecorder<'_>) -> Self {
        let x = bounds.x.floor() - 1.0;
        let y = bounds.y.floor() - 1.0;
        let whole = Rect {
            x,
            y,
            width: (bounds.x + bounds.width).ceil() - x + 1.0,
            height: (bounds.y + bounds.height).ceil() - y + 1.0,
        };
        if whole.width * whole.height <= MOST_AREA && whole.width.max(whole.height) <= MOST_LENGTH {
            return Self {
                rect: whole,
                tile: Size::new(MASK_SIDE, MASK_SIDE),
            };
        }
        let near = recording.near();
        let (x, width) = part_near((whole.x, whole.width), (near.x, near.width));
        let (y, height) = part_near((whole.y, whole.height), (near.y, near.height));
        let rect = Rect {
            x,
            y,
            width,
            height,
        };
        let tile = if rect.is_empty() {
            rect.size()
        } else {
            coarse_tile(rect, recording)
        };
        Self { rect, tile }
    }

    pub(crate) fn rect(&self) -> Rect {
        self.rect
    }

    // How many mask pixels a logical pixel gets.
    pub(crate) fn samples(&self) -> Size {
        Size::new(
            MASK_PIXELS / self.tile.width,
            MASK_PIXELS / self.tile.height,
        )
    }

    // Calls `each` with the part of the rect that each mask holds, side by side.
    pub(crate) fn for_each(&self, mut each: impl FnMut(Rect)) {
        let Self { rect, tile } = *self;
        let mut y = 0.0;
        while y < rect.height {
            let height = (rect.height - y).min(tile.height);
            let mut x = 0.0;
            while x < rect.width {
                let width = (rect.width - x).min(tile.width);
                each(Rect {
                    x: rect.x + x,
                    y: rect.y + y,
                    width,
                    height,
                });
                x += tile.width;
            }
            y += tile.height;
        }
    }
}

// What one mask holds where masks cover `rect`, a part of what is near the
// scope. A scope drawn small has more of that than masks of the usual fineness
// may cover. They are finer than the screen by the same scale then, so each
// holds more, first along the axis drawn smaller. The scope itself, however
// large, keeps the usual fineness.
fn coarse_tile(rect: Rect, recording: &CommandRecorder<'_>) -> Size {
    let scope = recording.around_scope();
    let share = rect.width / MOST_AREA.max(scope.width * scope.height) * rect.height;
    let drawn = recording.axis_scales();
    let ratio = drawn.height / drawn.width;
    let mut coarser = Size::new((share * ratio).sqrt(), (share / ratio).sqrt());
    if coarser.width < 1.0 {
        coarser = Size::new(1.0, share);
    } else if coarser.height < 1.0 {
        coarser = Size::new(share, 1.0);
    }
    let tile = |coarser: f32, length: f32, scope: f32| {
        let of_length = length / MOST_LENGTH.max(scope);
        (MASK_SIDE * coarser.max(of_length).max(1.0)).ceil()
    };
    Size::new(
        tile(coarser.width, rect.width, scope.width),
        tile(coarser.height, rect.height, scope.height),
    )
}

// The part of a span inside `near`, which lies on whole pixels, each a start
// and a length.
fn part_near((start, length): (f32, f32), (near_start, near_length): (f32, f32)) -> (f32, f32) {
    // The rounding of a far number moves the end by whole pixels.
    let rounding = ((start.abs() + length) * f32::EPSILON).floor();
    let end = (start + length + rounding).min(near_start + near_length);
    let start = start.max(near_start);
    (start, (end - start).max(0.0))
}
