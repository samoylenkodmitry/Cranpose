use std::ops::Range;

use cranpose_ui_graphics::whole;

/// The pixels of a part of a shadow's row that take one coverage.
#[derive(Clone, Debug, PartialEq)]
pub struct FlatRun {
    /// The places of the pixels in the part.
    pub places: Range<usize>,
    /// The coverage that each of them takes.
    pub coverage: f32,
}

impl FlatRun {
    /// A run without a pixel.
    pub const EMPTY: Self = Self {
        places: 0..0,
        coverage: 0.0,
    };

    /// The places beside the run in a part of `len` pixels.
    pub const fn beside(&self, len: usize) -> [Range<usize>; 2] {
        [0..self.places.start, self.places.end..len]
    }
}

/// The places of the pixels whose centres `holds`, among `len` pixels from
/// the column `first` on. The test holds one run of points around `middle`,
/// about `reach` to both sides.
pub fn places_held(
    first: i32,
    len: usize,
    middle: f32,
    reach: f32,
    holds: impl Fn(f32) -> bool,
) -> Range<usize> {
    let Some(last) = len.checked_sub(1) else {
        return 0..0;
    };
    let holds = |place: usize| holds(pixel_centre(first, place));
    let nearest = |x: f32| {
        let column = whole::to_i32(whole::floor(x));
        usize::try_from(column.saturating_sub(first)).map_or(0, |place| place.min(last))
    };
    let inside = nearest(middle);
    if !holds(inside) {
        return 0..0;
    }
    let mut start = nearest(middle - reach).min(inside);
    while !holds(start) {
        start += 1;
    }
    while start > 0 && holds(start - 1) {
        start -= 1;
    }
    let mut end = nearest(middle + reach).max(inside);
    while !holds(end) {
        end -= 1;
    }
    while end < last && holds(end + 1) {
        end += 1;
    }
    start..end + 1
}

/// Where the centre of the pixel at `place` lies, in a row of pixels from the
/// column `first` on.
#[inline]
pub fn pixel_centre(first: i32, place: usize) -> f32 {
    (first + place as i32) as f32 + 0.5
}
