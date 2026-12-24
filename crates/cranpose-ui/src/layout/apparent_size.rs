//! What stands around content sees of it, as Compose's `Placeable` tells it:
//! the nearest size that keeps the constraints of its measure. Content that
//! breaks them is centered on that size.

use cranpose_ui_layout::{Constraints, Placeable};

use crate::modifier::{Point, Size};

// Whether a measure policy or a layout modifier may answer a size that breaks
// the constraints that it was given.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnsweredSizes {
    KeepConstraints,
    MayBreakThem,
}

// The size nearest to `size` that keeps `constraints`.
fn nearest_size(size: Size, constraints: Constraints) -> Size {
    Size {
        width: size
            .width
            .min(constraints.max_width)
            .max(constraints.min_width),
        height: size
            .height
            .min(constraints.max_height)
            .max(constraints.min_height),
    }
}

#[inline]
fn keeps(size: Size, constraints: Constraints) -> bool {
    constraints.min_width <= size.width
        && size.width <= constraints.max_width
        && constraints.min_height <= size.height
        && size.height <= constraints.max_height
}

// Content that breaks the constraints it was measured under.
#[derive(Clone, Copy)]
pub(super) struct Centered {
    // The size that stands around the content.
    pub(super) size: Size,
    // From the origin of `size` to the origin of the content.
    pub(super) offset: Point,
}

impl Centered {
    // `None` for content of `size` that keeps `constraints`, as nearly all
    // does.
    #[inline]
    pub(super) fn of(size: Size, constraints: Constraints, density: f32) -> Option<Self> {
        if keeps(size, constraints) {
            None
        } else {
            Self::on_pixels(size, constraints, density)
        }
    }

    // The content `real` as the coordinator around it sees it.
    #[cold]
    #[inline(never)]
    pub(super) fn placeable(self, real: &Placeable) -> Placeable {
        let (x, y) = real.content_offset();
        Placeable::value_with_offset(
            self.size.width,
            self.size.height,
            real.node_id(),
            (x + self.offset.x, y + self.offset.y),
        )
        .with_alignment_lines(real.alignment_lines().translated(self.offset.y))
    }

    // A length that differs by less than a device pixel is the same one after
    // another rounding.
    #[cold]
    #[inline(never)]
    fn on_pixels(size: Size, constraints: Constraints, density: f32) -> Option<Self> {
        let nearest = nearest_size(size, constraints);
        let density = if density.is_finite() && density > 0.0 {
            density
        } else {
            1.0
        };
        let extra = |outer: f32, inner: f32| ((outer - inner) * density).round();
        let (x, y) = (
            extra(nearest.width, size.width),
            extra(nearest.height, size.height),
        );
        (x != 0.0 || y != 0.0).then(|| Self {
            size: nearest,
            offset: Point {
                x: (x / 2.0).trunc() / density,
                y: (y / 2.0).trunc() / density,
            },
        })
    }
}
