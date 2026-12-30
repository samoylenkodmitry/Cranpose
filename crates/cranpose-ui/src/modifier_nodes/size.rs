// The size modifier: the element that bounds its content's size. It is a
// plain element: a chain keeps its bounds as words.

use cranpose_foundation::{
    Constraints, InvalidationKind, Measurable, ModifierNodeContext, NodeCapabilities, PlainElement,
    PlainIntrinsic, PlainLayout, PlainLayoutFns, PrepareAt, Size,
};
use cranpose_ui_graphics::float::{at_least, at_most, is_finite_positive, within};

// Which of a size element's bounds a slot of its values holds, and the bit
// of its flags that says the slot holds a bound.
const MIN_WIDTH: usize = 0;
const MAX_WIDTH: usize = 1;
const MIN_HEIGHT: usize = 2;
const MAX_HEIGHT: usize = 3;
// The incoming constraints take precedence over the bounds.
const ENFORCE_INCOMING: u32 = 1 << 4;
// The values are the constraints the bounds ask for at a coordinator's
// density, each on a whole device pixel; the two bits after tell whether
// the bounds fixed the width and the height.
const PREPARED: u32 = 1 << 5;
const FIXED_WIDTH: u32 = 1 << 6;
const FIXED_HEIGHT: u32 = 1 << 7;

/// Element that bounds the size of its content: a plain element, which a
/// chain keeps as words.
///
/// Matches Kotlin: `SizeElement` in foundation-layout/src/commonMain/kotlin/androidx/compose/foundation/layout/Size.kt
#[derive(Debug, Clone, PartialEq)]
pub struct SizeElement {
    // The bounds in logical pixels, 0 for one left open.
    values: [f32; 4],
    flags: u32,
}

impl SizeElement {
    /// Creates an element that fixes the width and height, in logical pixels. A `None` length is
    /// left free. The incoming constraints take precedence.
    pub fn new(width: Option<f32>, height: Option<f32>) -> Self {
        Self::with_constraints(width, width, height, height, true)
    }

    /// Creates an element with the given widths and heights, in logical pixels. A `None` bound is
    /// left open. When `enforce_incoming` is true, the incoming constraints take precedence over
    /// these bounds.
    pub const fn with_constraints(
        min_width: Option<f32>,
        max_width: Option<f32>,
        min_height: Option<f32>,
        max_height: Option<f32>,
        enforce_incoming: bool,
    ) -> Self {
        let mut values = [0.0; 4];
        let mut flags = if enforce_incoming {
            ENFORCE_INCOMING
        } else {
            0
        };
        if let Some(value) = min_width {
            values[0] = value;
            flags |= 1 << 0;
        }
        if let Some(value) = max_width {
            values[1] = value;
            flags |= 1 << 1;
        }
        if let Some(value) = min_height {
            values[2] = value;
            flags |= 1 << 2;
        }
        if let Some(value) = max_height {
            values[3] = value;
            flags |= 1 << 3;
        }
        Self { values, flags }
    }

    pub(crate) const fn const_words(&self) -> [u32; 5] {
        [
            self.values[0].to_bits(),
            self.values[1].to_bits(),
            self.values[2].to_bits(),
            self.values[3].to_bits(),
            self.flags,
        ]
    }

    fn bound(&self, slot: usize) -> Option<f32> {
        (self.flags & (1 << slot) != 0).then_some(self.values[slot])
    }

    /// Returns the smallest width in logical pixels, or `None` for no minimum.
    pub fn min_width(&self) -> Option<f32> {
        self.bound(MIN_WIDTH)
    }

    /// Returns the largest width in logical pixels, or `None` for no maximum.
    pub fn max_width(&self) -> Option<f32> {
        self.bound(MAX_WIDTH)
    }

    /// Returns the smallest height in logical pixels, or `None` for no minimum.
    pub fn min_height(&self) -> Option<f32> {
        self.bound(MIN_HEIGHT)
    }

    /// Returns the largest height in logical pixels, or `None` for no maximum.
    pub fn max_height(&self) -> Option<f32> {
        self.bound(MAX_HEIGHT)
    }

    /// Returns whether the incoming constraints take precedence over these bounds.
    pub fn enforce_incoming(&self) -> bool {
        self.flags & ENFORCE_INCOMING != 0
    }

    // Whether the bounds of the axis whose slots are `min` and `max` fix
    // its size: both set, and equal.
    fn fixes(&self, min: usize, max: usize, fixed: u32) -> bool {
        if self.flags & PREPARED != 0 {
            return self.flags & fixed != 0;
        }
        self.bound(min).is_some() && self.bound(min) == self.bound(max)
    }

    fn fixes_width(&self) -> bool {
        self.fixes(MIN_WIDTH, MAX_WIDTH, FIXED_WIDTH)
    }

    fn fixes_height(&self) -> bool {
        self.fixes(MIN_HEIGHT, MAX_HEIGHT, FIXED_HEIGHT)
    }

    // Whether no bound of the axis whose slots are `min` and `max` is set.
    fn frees(&self, min: usize, max: usize) -> bool {
        self.flags & ((1 << min) | (1 << max)) == 0
    }

    // Exact prepared fixed size when all four bounds are set as equal pairs
    // and incoming constraints are enforced.
    #[inline]
    pub(crate) fn fixed_prepared_size(words: &[u32]) -> Option<Size> {
        const FIXED_PREPARED: u32 =
            0b1111 | ENFORCE_INCOMING | PREPARED | FIXED_WIDTH | FIXED_HEIGHT;
        if let [w0, w1, h0, h1, flags, ..] = *words
            && flags == FIXED_PREPARED
            && w0 == w1
            && h0 == h1
        {
            Some(Size {
                width: f32::from_bits(w0),
                height: f32::from_bits(h0),
            })
        } else {
            None
        }
    }

    // Whether `measure_hold` reads nothing of what the content holds for.
    #[inline]
    pub(crate) fn holds_alone(&self) -> bool {
        !self.enforce_incoming()
            || !(self.frees(MIN_WIDTH, MAX_WIDTH) || self.frees(MIN_HEIGHT, MAX_HEIGHT))
    }

    // The constraints the sizes ask for, each on a whole device pixel of
    // `density` as Compose's `SizeNode` rounds them: those a coordinator
    // prepared, or worked out here.
    fn target_constraints(&self, density: f32) -> Constraints {
        if self.flags & PREPARED != 0 {
            let [min_width, max_width, min_height, max_height] = self.values;
            return Constraints {
                min_width,
                max_width,
                min_height,
                max_height,
            };
        }
        self.round_targets(density)
    }

    fn round_fixed_targets(&self, density: f32) -> Constraints {
        use cranpose_ui_layout::round_to_grid;

        let valid_density = is_finite_positive(density);
        let round_axis = |raw: f32| {
            let max_v = if valid_density {
                round_to_grid(raw, density).max(0.0)
            } else {
                raw.max(0.0)
            };
            let min_v = if max_v.to_bits() == f32::INFINITY.to_bits() {
                0.0
            } else {
                max_v
            };
            (min_v, max_v)
        };
        let w_raw = self.values[MIN_WIDTH];
        let h_raw = self.values[MIN_HEIGHT];
        let (min_width, max_width) = round_axis(w_raw);
        let (min_height, max_height) = if h_raw.to_bits() == w_raw.to_bits() {
            (min_width, max_width)
        } else {
            round_axis(h_raw)
        };
        Constraints {
            min_width,
            max_width,
            min_height,
            max_height,
        }
    }

    fn round_targets(&self, density: f32) -> Constraints {
        use cranpose_ui_layout::round_to_px;

        if (self.flags & 0b1111) == 0b1111
            && self.values[MIN_WIDTH].to_bits() == self.values[MAX_WIDTH].to_bits()
            && self.values[MIN_HEIGHT].to_bits() == self.values[MAX_HEIGHT].to_bits()
        {
            return self.round_fixed_targets(density);
        }

        let max_width_dp = self.max_width();
        let max_width = max_width_dp.map_or(f32::INFINITY, |v| round_to_px(v, density).max(0.0));
        let max_height_dp = self.max_height();
        let max_height = max_height_dp.map_or(f32::INFINITY, |v| round_to_px(v, density).max(0.0));

        let min_width = self.min_width().map_or(0.0, |v| {
            let clamped = if max_width_dp.is_some_and(|max_dp| max_dp.to_bits() == v.to_bits()) {
                max_width
            } else {
                round_to_px(v, density).clamp(0.0, max_width)
            };
            if clamped.to_bits() == f32::INFINITY.to_bits() {
                0.0
            } else {
                clamped
            }
        });

        let min_height = self.min_height().map_or(0.0, |v| {
            let clamped = if max_height_dp.is_some_and(|max_dp| max_dp.to_bits() == v.to_bits()) {
                max_height
            } else {
                round_to_px(v, density).clamp(0.0, max_height)
            };
            if clamped.to_bits() == f32::INFINITY.to_bits() {
                0.0
            } else {
                clamped
            }
        });

        Constraints {
            min_width,
            max_width,
            min_height,
            max_height,
        }
    }
    #[inline]
    pub(crate) fn inner_constraints_prepared(&self, constraints: Constraints) -> Constraints {
        let [min_width, max_width, min_height, max_height] = self.values;
        self.inner_constraints_with_target(
            constraints,
            Constraints {
                min_width,
                max_width,
                min_height,
                max_height,
            },
        )
    }

    #[inline]
    fn inner_constraints(&self, constraints: Constraints, density: f32) -> Constraints {
        self.inner_constraints_with_target(constraints, self.target_constraints(density))
    }

    #[inline]
    fn inner_constraints_with_target(
        &self,
        constraints: Constraints,
        target: Constraints,
    ) -> Constraints {
        if self.enforce_incoming() {
            if constraints.min_width <= constraints.max_width
                && constraints.min_height <= constraints.max_height
            {
                if (self.flags & (PREPARED | FIXED_WIDTH | FIXED_HEIGHT))
                    == (PREPARED | FIXED_WIDTH | FIXED_HEIGHT)
                {
                    let width = within(
                        target.min_width,
                        constraints.min_width,
                        constraints.max_width,
                    );
                    let height = within(
                        target.min_height,
                        constraints.min_height,
                        constraints.max_height,
                    );
                    return Constraints {
                        min_width: width,
                        max_width: width,
                        min_height: height,
                        max_height: height,
                    };
                }
                return Constraints {
                    min_width: at_most(
                        at_least(target.min_width, constraints.min_width),
                        constraints.max_width,
                    ),
                    max_width: at_least(
                        at_most(target.max_width, constraints.max_width),
                        constraints.min_width,
                    ),
                    min_height: at_most(
                        at_least(target.min_height, constraints.min_height),
                        constraints.max_height,
                    ),
                    max_height: at_least(
                        at_most(target.max_height, constraints.max_height),
                        constraints.min_height,
                    ),
                };
            }
            Constraints {
                min_width: target
                    .min_width
                    .max(constraints.min_width)
                    .min(constraints.max_width),
                max_width: target
                    .max_width
                    .min(constraints.max_width)
                    .max(constraints.min_width),
                min_height: target
                    .min_height
                    .max(constraints.min_height)
                    .min(constraints.max_height),
                max_height: target
                    .max_height
                    .min(constraints.max_height)
                    .max(constraints.min_height),
            }
        } else {
            let resolved_min_width = if self.min_width().is_some() {
                target.min_width
            } else {
                constraints.min_width.min(target.max_width)
            };
            let resolved_max_width = if self.max_width().is_some() {
                target.max_width
            } else {
                constraints.max_width.max(target.min_width)
            };
            let resolved_min_height = if self.min_height().is_some() {
                target.min_height
            } else {
                constraints.min_height.min(target.max_height)
            };
            let resolved_max_height = if self.max_height().is_some() {
                target.max_height
            } else {
                constraints.max_height.max(target.min_height)
            };
            Constraints {
                min_width: resolved_min_width,
                max_width: resolved_max_width,
                min_height: resolved_min_height,
                max_height: resolved_max_height,
            }
        }
    }

    #[inline]
    pub(crate) fn place_size_prepared(
        &self,
        wrapped_constraints: Constraints,
        child: Size,
    ) -> Size {
        let [min_width, _, min_height, _] = self.values;
        let width = if self.flags & FIXED_WIDTH != 0
            && min_width >= wrapped_constraints.min_width
            && min_width <= wrapped_constraints.max_width
        {
            min_width
        } else {
            child.width
        };
        let height = if self.flags & FIXED_HEIGHT != 0
            && min_height >= wrapped_constraints.min_height
            && min_height <= wrapped_constraints.max_height
        {
            min_height
        } else {
            child.height
        };
        Size { width, height }
    }

    #[inline]
    fn place_size(&self, wrapped_constraints: Constraints, child: Size, density: f32) -> Size {
        let target = self.target_constraints(density);
        let width = if self.fixes_width()
            && target.min_width >= wrapped_constraints.min_width
            && target.min_width <= wrapped_constraints.max_width
        {
            target.min_width
        } else {
            child.width
        };
        let height = if self.fixes_height()
            && target.min_height >= wrapped_constraints.min_height
            && target.min_height <= wrapped_constraints.max_height
        {
            target.min_height
        } else {
            child.height
        };
        Size { width, height }
    }
}

impl PlainElement for SizeElement {
    const WORDS: usize = 5;
    const CAPABILITIES: NodeCapabilities = NodeCapabilities::LAYOUT;
    const UPDATE_INVALIDATION: Option<InvalidationKind> = Some(InvalidationKind::Layout);
    const LAYOUT: Option<&'static PlainLayoutFns> = Some(&PlainLayoutFns::of::<Self>());

    #[inline]
    fn to_words(&self, words: &mut [u32]) {
        let [a, b, c, d] = self.values.map(f32::to_bits);
        words.copy_from_slice(&[a, b, c, d, self.flags]);
    }

    // One length check for the five words, where an index each would
    // check five times. A coordinator hands more words than the element's.
    #[inline]
    fn from_words(words: &[u32]) -> Self {
        let (values, flags) = match *words {
            [a, b, c, d, flags, ..] => ([a, b, c, d], flags),
            _ => ([0; 4], 0),
        };
        Self {
            values: values.map(f32::from_bits),
            flags,
        }
    }
}

impl PlainLayout for SizeElement {
    const PREPARES: bool = true;

    fn prepared(self, at: PrepareAt) -> Self {
        let target = self.round_targets(at.density);
        let mut flags = self.flags | PREPARED;
        if self.fixes_width() {
            flags |= FIXED_WIDTH;
        }
        if self.fixes_height() {
            flags |= FIXED_HEIGHT;
        }
        Self {
            values: [
                target.min_width,
                target.max_width,
                target.min_height,
                target.max_height,
            ],
            flags,
        }
    }

    fn measure_hold(
        &self,
        density: f32,
        _constraints: Constraints,
        size: Size,
        wrapped: cranpose_ui_layout::WrappedHold,
    ) -> Option<cranpose_ui_layout::ConstraintsHold> {
        if !self.enforce_incoming() {
            return None;
        }
        let target = self.target_constraints(density);
        Some(cranpose_ui_layout::ConstraintsHold {
            width: size_axis_hold(
                (self.fixes_width(), self.frees(MIN_WIDTH, MAX_WIDTH)),
                target.min_width,
                size.width,
                wrapped.hold.map(|hold| hold.width),
            )?,
            height: size_axis_hold(
                (self.fixes_height(), self.frees(MIN_HEIGHT, MAX_HEIGHT)),
                target.min_height,
                size.height,
                wrapped.hold.map(|hold| hold.height),
            )?,
        })
    }

    fn measure(
        &self,
        context: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        let density = context.density();
        let wrapped_constraints = self.inner_constraints(constraints, density);
        let placeable = measurable.measure(wrapped_constraints);
        let size = self.place_size(
            wrapped_constraints,
            Size {
                width: placeable.width(),
                height: placeable.height(),
            },
            density,
        );
        cranpose_ui_layout::LayoutModifierMeasureResult::with_size(size)
    }

    fn intrinsic(&self, measurable: &dyn Measurable, kind: PlainIntrinsic, density: f32) -> f32 {
        let axis = if kind.is_width() {
            SizeAxis::Width
        } else {
            SizeAxis::Height
        };
        size_intrinsic(
            self.target_constraints(density),
            axis,
            self.enforce_incoming(),
            kind.cross(),
            |cross| kind.at(cross).of(measurable),
        )
    }

    fn intrinsic_range(
        &self,
        measurable: &dyn Measurable,
        kind: PlainIntrinsic,
        density: f32,
    ) -> cranpose_ui_layout::HeldIntrinsic {
        let target = self.target_constraints(density);
        let (target_min, target_max) = if kind.is_width() {
            (target.min_width, target.max_width)
        } else {
            (target.min_height, target.max_height)
        };
        if target_min.to_bits() == target_max.to_bits() && target_max.is_finite() {
            return cranpose_ui_layout::HeldIntrinsic::any(target_max);
        }
        cranpose_ui_layout::HeldIntrinsic::exact(
            self.intrinsic(measurable, kind, density),
            kind.cross(),
        )
    }
}

// One axis of what a size modifier that enforces incoming constraints
// holds for: a fixed size that fit holds while the bounds allow it, and an
// axis it leaves unsized, as `free` tells, passes the bounds to its content
// and holds what the content holds.
fn size_axis_hold(
    (fixed, free): (bool, bool),
    target: f32,
    size: f32,
    wrapped: Option<cranpose_ui_layout::AxisHold>,
) -> Option<cranpose_ui_layout::AxisHold> {
    if fixed && size == target {
        Some(cranpose_ui_layout::AxisHold::sized(target))
    } else if free {
        wrapped
    } else {
        None
    }
}

#[derive(Clone, Copy)]
enum SizeAxis {
    Width,
    Height,
}

fn size_intrinsic(
    target: Constraints,
    axis: SizeAxis,
    enforce_incoming: bool,
    cross: f32,
    intrinsic: impl FnOnce(f32) -> f32,
) -> f32 {
    let (target_min, target_max, cross_min, cross_max) = match axis {
        SizeAxis::Width => (
            target.min_width,
            target.max_width,
            target.min_height,
            target.max_height,
        ),
        SizeAxis::Height => (
            target.min_height,
            target.max_height,
            target.min_width,
            target.max_width,
        ),
    };
    if target_min == target_max && target_max != f32::INFINITY {
        target_max
    } else {
        let child_cross = if enforce_incoming {
            cross
        } else {
            cross.clamp(cross_min, cross_max)
        };
        intrinsic(child_cross).clamp(target_min, target_max)
    }
}
