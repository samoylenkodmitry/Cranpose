use std::ops::Range;

use bytemuck::{Pod, Zeroable};

use crate::{
    Rect, ShapeRecordBody, ShapeRecordCurve, Trapezoid,
    float::{at_least, at_most, same_bits},
    record::{OPEN_LEFT_BIT, OPEN_RIGHT_BIT, PATH_BIT, rect_row},
};

/// One upright side of the slices of a path fill, in instance-buffer layout.
///
/// Two neighbours in the list bound a slice. Slices that meet share the side
/// between them, and [`Self::ENDS`] marks a side after which no slice goes on.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct SliceSide {
    /// Where the side stands, as an x coordinate.
    pub x: f32,
    /// The y of its upper end.
    pub top: f32,
    /// The y of its lower end.
    pub bottom: f32,
    /// The path that the side belongs to, in the low [`Self::PATH_BITS`], and
    /// above them which sides of the slice from here on are open and whether
    /// the side ends its slices.
    pub word: u32,
}

impl SliceSide {
    /// How many low bits of [`Self::word`] name the path: in a recording by
    /// the index of its record.
    pub const PATH_BITS: u32 = 28;
    /// The slice between this side and the next one has an open left side.
    pub const OPENS_LEFT: u32 = 1 << 28;
    /// The slice between this side and the next one has an open right side.
    pub const OPENS_RIGHT: u32 = 1 << 29;
    /// No slice goes on from this side.
    pub const ENDS: u32 = 1 << 30;

    const PATH_MASK: u32 = (1 << Self::PATH_BITS) - 1;

    /// The side as one of the path that `path` names, in the low
    /// [`Self::PATH_BITS`].
    #[inline]
    #[must_use]
    pub fn of_path(self, path: u32) -> Self {
        Self {
            word: (self.word & !Self::PATH_MASK) | path,
            ..self
        }
    }

    /// The path that the side belongs to.
    #[inline]
    pub fn path(self) -> u32 {
        self.word & Self::PATH_MASK
    }

    // The slice between this side and `far`, the next one, unless this side ends
    // its slices.
    pub(crate) fn slice_to(self, far: Self) -> Option<Trapezoid> {
        (self.word & Self::ENDS == 0).then_some(Trapezoid {
            left: self.x,
            right: far.x,
            top: [self.top, far.top],
            bottom: [self.bottom, far.bottom],
            open_left: self.word & Self::OPENS_LEFT != 0,
            open_right: self.word & Self::OPENS_RIGHT != 0,
        })
    }

    // The two sides of one slice that no other shares a side with.
    pub(crate) fn pair_of(slice: &Trapezoid) -> [Self; 2] {
        [
            Self {
                x: slice.left,
                top: slice.top[0],
                bottom: slice.bottom[0],
                word: (u32::from(slice.open_left) * Self::OPENS_LEFT)
                    | (u32::from(slice.open_right) * Self::OPENS_RIGHT),
            },
            Self {
                x: slice.right,
                top: slice.top[1],
                bottom: slice.bottom[1],
                word: Self::ENDS,
            },
        ]
    }

    // Whether the two are one side, whichever slices lie at them.
    pub(crate) fn meets(self, other: Self) -> bool {
        same_bits(
            [self.x, self.top, self.bottom],
            [other.x, other.top, other.bottom],
        )
    }
}

// Lays the sides of `slices` out in `sides`. A slice shares the side before it
// where it goes on from there.
pub(crate) fn lay_sides(sides: &mut Vec<SliceSide>, slices: &[Trapezoid]) {
    let from = sides.len();
    sides.reserve(slices.len() + 1);
    for [near, far] in slices.iter().map(SliceSide::pair_of) {
        match sides[from..].last_mut() {
            Some(last) if last.meets(near) => *last = near,
            _ => sides.push(near),
        }
        sides.push(far);
    }
}

// A side from which a slice goes on, until its word tells of an end or an opening.
#[inline]
pub(crate) fn side_at([x, top, bottom]: [f32; 3]) -> SliceSide {
    SliceSide {
        x,
        top,
        bottom,
        word: 0,
    }
}

// The box of the slices that `sides` bound.
pub(crate) fn bounds_of(sides: &[SliceSide]) -> Rect {
    let mut bounds = SideBounds::EMPTY;
    sides.iter().for_each(|side| bounds.include(side));
    bounds.rect()
}

// The box of the sides included so far.
pub(crate) struct SideBounds {
    min: [f32; 2],
    max: [f32; 2],
}

impl SideBounds {
    pub(crate) const EMPTY: Self = Self {
        min: [f32::INFINITY; 2],
        max: [f32::NEG_INFINITY; 2],
    };

    #[inline]
    pub(crate) fn include(&mut self, side: &SliceSide) {
        let Self { min, max } = self;
        *min = [at_most(min[0], side.x), at_most(min[1], side.top)];
        *max = [at_least(max[0], side.x), at_least(max[1], side.bottom)];
    }

    pub(crate) fn rect(self) -> Rect {
        let Self { min, max } = self;
        Rect {
            x: min[0],
            y: min[1],
            width: max[0] - min[0],
            height: max[1] - min[1],
        }
    }
}

/// The slices that `sides` bound, in the order in which they were recorded.
pub fn slices_of(sides: &[SliceSide]) -> impl Iterator<Item = Trapezoid> + '_ {
    sides
        .windows(2)
        .filter_map(|pair| pair[0].slice_to(pair[1]))
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl ShapeRecordBody {
    /// Whether the record is a path fill, whose slices lie between the sides
    /// that [`Self::path_sides`] names.
    #[inline]
    pub fn is_path(&self) -> bool {
        self.flags & PATH_BIT != 0
    }

    /// The range of its recording's sides that bound the slices of a path.
    #[inline]
    pub fn path_sides(&self) -> Range<usize> {
        let start = self.arc_geometry[0].to_bits() as usize;
        start..start + self.arc_geometry[1].to_bits() as usize
    }

    /// The path with its sides at `sides`.
    #[inline]
    #[must_use]
    pub fn with_path_sides(self, sides: Range<u32>) -> Self {
        Self {
            arc_geometry: [
                f32::from_bits(sides.start),
                f32::from_bits(sides.end - sides.start),
                0.0,
                0.0,
            ],
            ..self
        }
    }

    /// One slice of the path as a record of its own, for a program that draws
    /// records alone: the slice's corners ride in the arc column.
    pub fn slice(&self, slice: &Trapezoid) -> Self {
        let open = (u32::from(slice.open_left) * OPEN_LEFT_BIT)
            | (u32::from(slice.open_right) * OPEN_RIGHT_BIT);
        Self {
            rect: rect_row(slice.bounds()),
            flags: (self.flags & !PATH_BIT) | open,
            arc_geometry: [slice.top[0], slice.top[1], slice.bottom[0], slice.bottom[1]],
            ..*self
        }
    }
}

impl ShapeRecordCurve {
    /// The curve of one slice of the path whose curve this is. Its sides and
    /// its width, which is never zero, ride in the normalised column, so no
    /// slice's row equals a band's, whose trig the GPU writes into its radii.
    pub fn slice(&self, slice: &Trapezoid) -> Self {
        Self {
            radii: self.radii,
            arc_normalized: [slice.left, slice.right, slice.right - slice.left, 0.0],
        }
    }
}
