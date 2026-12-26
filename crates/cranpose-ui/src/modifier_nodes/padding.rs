// The padding modifier: the element that insets its content. It is a plain
// element: a chain keeps its insets as words.

use cranpose_foundation::{
    Constraints, Measurable, ModifierNodeContext, NodeCapabilities, PlainElement, PlainIntrinsic,
    PlainLayout, PlainLayoutFns, PrepareAt, Size,
};

use crate::modifier::EdgeInsets;

/// Element that insets its content: a plain element, which a chain keeps
/// as words.
#[derive(Debug, Clone, PartialEq)]
pub struct PaddingElement {
    padding: EdgeInsets,
    // Whether `padding` is on the whole device pixels of a coordinator's
    // density already: see `PlainLayout::prepared`.
    on_device_pixels: bool,
}

impl PaddingElement {
    /// Creates an element that pads its content by `padding`, in logical pixels.
    pub fn new(padding: EdgeInsets) -> Self {
        Self {
            padding,
            on_device_pixels: false,
        }
    }

    /// Returns the padding on each edge, in logical pixels.
    pub fn padding(&self) -> EdgeInsets {
        self.padding
    }

    // The padding with each side on a whole device pixel of `density`:
    // that a coordinator prepared, or worked out here.
    fn device(&self, density: f32) -> EdgeInsets {
        if self.on_device_pixels {
            self.padding
        } else {
            device_padding(self.padding, density)
        }
    }

    #[inline]
    pub(crate) fn inner_constraints_prepared(&self, constraints: Constraints) -> Constraints {
        let padding = self.padding;
        let horizontal_padding = padding.horizontal_sum();
        let vertical_padding = padding.vertical_sum();
        Constraints {
            min_width: (constraints.min_width - horizontal_padding).max(0.0),
            max_width: (constraints.max_width - horizontal_padding).max(0.0),
            min_height: (constraints.min_height - vertical_padding).max(0.0),
            max_height: (constraints.max_height - vertical_padding).max(0.0),
        }
    }

    #[inline]
    pub(crate) fn place_size_prepared(
        &self,
        constraints: Constraints,
        child: Size,
    ) -> (Size, crate::modifier::Point) {
        let padding = self.padding;
        let (width, height) = constraints.constrain(
            child.width + padding.horizontal_sum(),
            child.height + padding.vertical_sum(),
        );
        (
            Size { width, height },
            crate::modifier::Point {
                x: padding.left,
                y: padding.top,
            },
        )
    }

    #[inline]
    fn inner_constraints(&self, constraints: Constraints, density: f32) -> Constraints {
        let padding = self.device(density);
        Self {
            padding,
            on_device_pixels: true,
        }
        .inner_constraints_prepared(constraints)
    }

    #[inline]
    fn place_size(
        &self,
        constraints: Constraints,
        child: Size,
        density: f32,
    ) -> (Size, crate::modifier::Point) {
        let padding = self.device(density);
        Self {
            padding,
            on_device_pixels: true,
        }
        .place_size_prepared(constraints, child)
    }

    #[inline]
    pub(crate) fn direct_intrinsic_axes(
        &self,
        kind: crate::widgets::nodes::IntrinsicKind,
        density: f32,
    ) -> (f32, f32) {
        let axis = if kind.is_width() {
            PaddingAxis::Width
        } else {
            PaddingAxis::Height
        };
        padding_axes(self.device(density), axis)
    }
}

impl PlainElement for PaddingElement {
    const WORDS: usize = 5;
    const CAPABILITIES: NodeCapabilities = NodeCapabilities::LAYOUT;
    const LAYOUT: Option<&'static PlainLayoutFns> = Some(&PlainLayoutFns::of::<Self>());

    #[inline]
    fn to_words(&self, words: &mut [u32]) {
        let EdgeInsets {
            left,
            top,
            right,
            bottom,
        } = self.padding;
        let [left, top, right, bottom] = [left, top, right, bottom].map(f32::to_bits);
        words.copy_from_slice(&[left, top, right, bottom, u32::from(self.on_device_pixels)]);
    }

    #[inline]
    fn from_words(words: &[u32]) -> Self {
        let (sides, on_device_pixels) = match *words {
            [left, top, right, bottom, prepared, ..] => ([left, top, right, bottom], prepared),
            _ => ([0; 4], 0),
        };
        let [left, top, right, bottom] = sides.map(f32::from_bits);
        Self {
            padding: EdgeInsets {
                left,
                top,
                right,
                bottom,
            },
            on_device_pixels: on_device_pixels != 0,
        }
    }
}

impl PlainLayout for PaddingElement {
    const PREPARES: bool = true;

    fn prepared(self, at: PrepareAt) -> Self {
        Self {
            padding: self.device(at.density),
            on_device_pixels: true,
        }
    }

    fn measure_hold(
        &self,
        density: f32,
        _constraints: Constraints,
        size: Size,
        wrapped: cranpose_ui_layout::WrappedHold,
    ) -> Option<cranpose_ui_layout::ConstraintsHold> {
        let inner = wrapped.hold?;
        let padding = self.device(density);
        let horizontal = padding.horizontal_sum();
        let vertical = padding.vertical_sum();
        // A padded size the bounds cut changes with them.
        if size.width != wrapped.size.width + horizontal
            || size.height != wrapped.size.height + vertical
        {
            return None;
        }
        cranpose_ui_layout::ConstraintsHold {
            width: inner.width.outset(horizontal),
            height: inner.height.outset(vertical),
        }
        .intersect(cranpose_ui_layout::ConstraintsHold::sized(
            size.width,
            size.height,
        ))
    }

    fn measure(
        &self,
        context: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        let density = context.density();
        let inner_constraints = self.inner_constraints(constraints, density);
        let inner_placeable = measurable.measure(inner_constraints);
        let (size, offset) = self.place_size(
            constraints,
            Size {
                width: inner_placeable.width(),
                height: inner_placeable.height(),
            },
            density,
        );
        cranpose_ui_layout::LayoutModifierMeasureResult::new(size, offset.x, offset.y)
    }

    fn intrinsic(&self, measurable: &dyn Measurable, kind: PlainIntrinsic, density: f32) -> f32 {
        let padding = self.device(density);
        let axis = if kind.is_width() {
            PaddingAxis::Width
        } else {
            PaddingAxis::Height
        };
        let (along, across) = padding_axes(padding, axis);
        kind.at((kind.cross() - across).max(0.0)).of(measurable) + along
    }
}

#[derive(Clone, Copy)]
enum PaddingAxis {
    Width,
    Height,
}

#[inline]
fn padding_axes(padding: EdgeInsets, axis: PaddingAxis) -> (f32, f32) {
    match axis {
        PaddingAxis::Width => (padding.horizontal_sum(), padding.vertical_sum()),
        PaddingAxis::Height => (padding.vertical_sum(), padding.horizontal_sum()),
    }
}

// `padding` with each side on a whole device pixel of `density`, as
// Compose's `roundToPx` puts every padding side.
pub(crate) fn device_padding(padding: EdgeInsets, density: f32) -> EdgeInsets {
    use cranpose_ui_layout::round_to_px;
    let l = padding.left.to_bits();
    let t = padding.top.to_bits();
    let r = padding.right.to_bits();
    let b = padding.bottom.to_bits();
    if l == r && t == b {
        let h = round_to_px(padding.left, density);
        let v = if l == t {
            h
        } else {
            round_to_px(padding.top, density)
        };
        return EdgeInsets {
            left: h,
            top: v,
            right: h,
            bottom: v,
        };
    }
    EdgeInsets {
        left: round_to_px(padding.left, density),
        top: round_to_px(padding.top, density),
        right: round_to_px(padding.right, density),
        bottom: round_to_px(padding.bottom, density),
    }
}
