//! Core layout traits and types shared by Compose UI widgets.

use std::{any::Any, fmt, rc::Rc};

use cranpose_core::NodeId;
use cranpose_ui_graphics::Size;

use crate::{
    Alignment, HorizontalAlignment, Measurables, VerticalAlignment, constraints::Constraints,
};

/// The part of a child's [`ParentData`] that a Row or Column reads. Compose's
/// `RowColumnParentData`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FlexParentData {
    /// Weight for distributing remaining space in the main axis.
    /// If > 0.0, this child participates in weighted distribution.
    pub weight: f32,

    /// Whether to fill the allocated space when using weight.
    /// If true, child gets tight constraints; if false, child gets loose constraints.
    pub fill: bool,

    /// Where the child sits across a Row, over the Row's own alignment.
    pub row_alignment: Option<VerticalAlignment>,

    /// Aligns the child's first baseline with those of the Row's other
    /// children that ask for it.
    pub row_baseline: bool,

    /// Where the child sits across a Column, over the Column's own alignment.
    pub column_alignment: Option<HorizontalAlignment>,
}

impl FlexParentData {
    /// Whether the child takes a share of the room left over.
    pub fn has_weight(&self) -> bool {
        self.weight > 0.0
    }
}

impl From<&ParentData> for FlexParentData {
    fn from(data: &ParentData) -> Self {
        Self {
            weight: data.weight,
            fill: data.fill,
            row_alignment: data.row_alignment,
            row_baseline: data.row_baseline,
            column_alignment: data.column_alignment,
        }
    }
}

/// Data a child's modifier gives one kind of parent layout, which that
/// layout's measure policy reads by its type: a grid cell, or the data of
/// an app's own layout. Compose's `ParentDataModifierNode` data. Every
/// `'static` type with `Debug` and `PartialEq` is layout data.
pub trait LayoutData: Any + fmt::Debug {
    /// Whether `other` holds the same data, so a parent can keep its last
    /// measure.
    fn same_as(&self, other: &dyn LayoutData) -> bool;
}

impl<T: Any + fmt::Debug + PartialEq> LayoutData for T {
    fn same_as(&self, other: &dyn LayoutData) -> bool {
        let other: &dyn Any = other;
        other.downcast_ref::<T>().is_some_and(|other| other == self)
    }
}

/// Layout metadata supplied by a child for its direct parent.
///
/// Weight/fill apply to Row and Column. Alignment values override the
/// corresponding parent layout's default alignment for this child only.
#[derive(Clone, Debug, Default)]
pub struct ParentData {
    /// The child's share of a Row's or Column's room left over; 0 for none.
    pub weight: f32,
    /// Whether a weighted child fills its share or may be smaller.
    pub fill: bool,
    /// Where the child sits in a Box, over the Box's own alignment.
    pub box_alignment: Option<Alignment>,
    /// Where the child sits across a Row, over the Row's own alignment.
    pub row_alignment: Option<VerticalAlignment>,
    /// Aligns this child's first baseline with other baseline-aligned Row children.
    pub row_baseline: bool,
    /// Where the child sits across a Column, over the Column's own alignment.
    pub column_alignment: Option<HorizontalAlignment>,
    /// The fraction of the parent's width the child's outermost horizontal
    /// fill modifier asks for; 0 without one. A FlexBox reads it as the
    /// child's default grow. Compose's `FillModifierParentData`.
    pub fill_width_fraction: f32,
    /// The same for height.
    pub fill_height_fraction: f32,
    /// The data of the child's outermost [`LayoutData`] modifier, for a
    /// parent that reads it by its type.
    pub layout_data: Option<Rc<dyn LayoutData>>,
}

impl PartialEq for ParentData {
    fn eq(&self, other: &Self) -> bool {
        self.weight == other.weight
            && self.fill == other.fill
            && self.box_alignment == other.box_alignment
            && self.row_alignment == other.row_alignment
            && self.row_baseline == other.row_baseline
            && self.column_alignment == other.column_alignment
            && self.fill_width_fraction == other.fill_width_fraction
            && self.fill_height_fraction == other.fill_height_fraction
            && match (&self.layout_data, &other.layout_data) {
                (None, None) => true,
                (Some(data), Some(other)) => Rc::ptr_eq(data, other) || data.same_as(&**other),
                _ => false,
            }
    }
}

impl ParentData {
    /// Whether the child takes a share of the room left over.
    pub fn has_weight(&self) -> bool {
        self.weight > 0.0
    }

    /// The child's [`LayoutData`] when it is a `T`.
    pub fn layout_data<T: Any>(&self) -> Option<&T> {
        let data: &dyn Any = self.layout_data.as_deref()?;
        data.downcast_ref()
    }
}

/// Object capable of measuring a layout child and exposing intrinsic sizes.
pub trait Measurable {
    /// Measures the child with the provided constraints, returning a [`Placeable`].
    fn measure(&self, constraints: Constraints) -> Placeable;

    /// The size the last measure gave its parent and the incoming
    /// constraints that measurement holds for: see
    /// [`crate::ConstraintsHold`]. `None`, the default, when it cannot tell.
    fn measured_hold(&self) -> Option<(Size, crate::ConstraintsHold)> {
        None
    }

    /// Returns the minimum width achievable for the given height.
    fn min_intrinsic_width(&self, height: f32) -> f32;

    /// Returns the maximum width achievable for the given height.
    fn max_intrinsic_width(&self, height: f32) -> f32;

    /// Returns the minimum height achievable for the given width.
    fn min_intrinsic_height(&self, width: f32) -> f32;

    /// Returns the maximum height achievable for the given width.
    fn max_intrinsic_height(&self, width: f32) -> f32;

    /// Returns the intrinsic size `kind` names together with the cross-axis
    /// range over which that size holds. The default delegates to the four
    /// plain intrinsic methods and holds for `kind.cross()` alone.
    fn intrinsic_range(&self, kind: crate::IntrinsicKind) -> crate::HeldIntrinsic {
        let size = match kind {
            crate::IntrinsicKind::MinWidth(height) => self.min_intrinsic_width(height),
            crate::IntrinsicKind::MaxWidth(height) => self.max_intrinsic_width(height),
            crate::IntrinsicKind::MinHeight(width) => self.min_intrinsic_height(width),
            crate::IntrinsicKind::MaxHeight(width) => self.max_intrinsic_height(width),
        };
        crate::HeldIntrinsic::exact(size, kind.cross())
    }

    /// What the child's modifier gives its direct parent: nothing by default.
    fn parent_data(&self) -> ParentData {
        ParentData::default()
    }

    /// The part of [`Measurable::parent_data`] that a Row or Column reads. A
    /// measurable that keeps its parent data elsewhere may answer without the
    /// rest of it.
    fn flex_parent_data(&self) -> FlexParentData {
        FlexParentData::from(&self.parent_data())
    }
}

// A reference measures as what it refers to, so a list of
// `&dyn Measurable` holds children of several types.
impl<M: Measurable + ?Sized> Measurable for &M {
    fn measure(&self, constraints: Constraints) -> Placeable {
        (**self).measure(constraints)
    }

    fn measured_hold(&self) -> Option<(Size, crate::ConstraintsHold)> {
        (**self).measured_hold()
    }

    fn min_intrinsic_width(&self, height: f32) -> f32 {
        (**self).min_intrinsic_width(height)
    }

    fn max_intrinsic_width(&self, height: f32) -> f32 {
        (**self).max_intrinsic_width(height)
    }

    fn min_intrinsic_height(&self, width: f32) -> f32 {
        (**self).min_intrinsic_height(width)
    }

    fn max_intrinsic_height(&self, width: f32) -> f32 {
        (**self).max_intrinsic_height(width)
    }

    fn intrinsic_range(&self, kind: crate::IntrinsicKind) -> crate::HeldIntrinsic {
        (**self).intrinsic_range(kind)
    }

    fn flex_parent_data(&self) -> FlexParentData {
        (**self).flex_parent_data()
    }

    fn parent_data(&self) -> ParentData {
        (**self).parent_data()
    }
}

/// Result of running a measurement pass for a single child: its size, node
/// and alignment lines. A policy places the child with a [`Placement`] of
/// that node in its [`MeasureResult`], where Compose calls
/// `Placeable.place` in its `layout` block.
pub struct Placeable {
    width: f32,
    height: f32,
    node_id: NodeId,
    // Reads the alignment lines of the node, for whoever asks.
    alignment_lines: Option<fn(NodeId) -> crate::AlignmentLines>,
}

impl Placeable {
    /// A placeable of `width` by `height` for the node `node_id`.
    pub fn value(width: f32, height: f32, node_id: NodeId) -> Self {
        Self {
            width,
            height,
            node_id,
            alignment_lines: None,
        }
    }

    /// Returns the measured width of the child.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// Returns the measured height of the child.
    pub fn height(&self) -> f32 {
        self.height
    }

    /// Returns the identifier for the underlying layout node.
    pub fn node_id(&self) -> NodeId {
        self.node_id
    }

    /// Takes the alignment lines from `read`, given the node of this
    /// placeable, each time somebody asks for them.
    pub fn with_alignment_lines_from(mut self, read: fn(NodeId) -> crate::AlignmentLines) -> Self {
        self.alignment_lines = Some(read);
        self
    }

    /// Returns the text baselines relative to this placeable's top edge.
    pub fn alignment_lines(&self) -> crate::AlignmentLines {
        self.alignment_lines
            .map_or_default(|read| read(self.node_id))
    }
}

/// Scope for measurement operations.
///
/// This is Compose's `MeasureScope` -- the receiver `MeasurePolicy.measure` runs
/// on, which is what lets a measure pass see the density of the subtree it is
/// measuring rather than some process-wide default. There is no sensible
/// fallback value for either method: a policy that reads density must be given
/// the real grid, so both are required rather than defaulted.
pub trait MeasureScope {
    /// Returns the current density for converting Dp to pixels.
    fn density(&self) -> f32;

    /// Returns the current font scale for converting Sp to pixels.
    fn font_scale(&self) -> f32;
}

/// Policy responsible for measuring and placing children. A layout compares
/// the policy it is given with the one its node holds, through [`Any`].
pub trait MeasurePolicy: Any {
    /// Runs the measurement pass with the provided children and constraints.
    fn measure(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult;

    /// Runs measurement into caller-owned placement storage.
    ///
    /// The default preserves the public [`MeasurePolicy::measure`] contract for custom
    /// policies. Built-in policies override this to avoid allocating a fresh placement
    /// vector on every measure pass.
    fn measure_into(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
    ) -> Measurement {
        let result = self.measure(scope, measurables, constraints);
        placements.clear();
        placements.extend(result.placements);
        Measurement {
            size: result.size,
            alignment_lines: result.alignment_lines,
        }
    }

    /// The incoming constraints the measure that sized the layout `size`
    /// under `constraints` holds for, when the policy can tell: see
    /// [`crate::ConstraintsHold`]. Every constraints inside must keep `size`
    /// within them, because content that breaks its constraints is placed by
    /// what they allow. `None`, the default, holds for `constraints` alone.
    fn measure_hold(
        &self,
        _measurables: Measurables<'_>,
        _constraints: Constraints,
        _size: Size,
    ) -> Option<crate::ConstraintsHold> {
        None
    }

    /// Runs [`Self::measure_into`] and writes [`Self::measure_hold`] into `hold`.
    ///
    /// Built-in policies override this to skip [`Self::measure_hold`] when
    /// measurement already proves the layout cannot hold for other constraints.
    fn measure_into_with_hold(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
        hold: &mut Option<crate::ConstraintsHold>,
    ) -> Measurement {
        let measurement = self.measure_into(scope, measurables, constraints, placements);
        *hold = self.measure_hold(measurables, constraints, measurement.size);
        measurement
    }

    /// Whether this policy may lay its children out otherwise when a child's
    /// parent data goes from `before` to `after`. The default reads all of
    /// it; a policy that reads part of it answers for that part, so a change
    /// elsewhere keeps its measurement.
    fn reads_parent_data_change(&self, before: &ParentData, after: &ParentData) -> bool {
        before != after
    }

    /// Whether the measure under `constraints` gave a size and child
    /// positions that no child's size enters: a child that measures to
    /// another size then leaves this layout as it is, and the layout keeps
    /// its measurement. `false`, the default, measures the layout again.
    fn ignores_child_sizes(
        &self,
        _measurables: Measurables<'_>,
        _constraints: Constraints,
    ) -> bool {
        false
    }

    /// Computes the minimum intrinsic width of this policy.
    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32;

    /// Computes the maximum intrinsic width of this policy.
    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32;

    /// Computes the minimum intrinsic height of this policy.
    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32;

    /// Computes the maximum intrinsic height of this policy.
    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32;

    /// Computes the intrinsic size `kind` names together with the cross-axis
    /// range over which that size holds. The default delegates to the four
    /// plain intrinsic methods and holds for `kind.cross()` alone.
    fn intrinsic_range(
        &self,
        measurables: Measurables<'_>,
        kind: crate::IntrinsicKind,
    ) -> crate::HeldIntrinsic {
        let size = match kind {
            crate::IntrinsicKind::MinWidth(height) => self.min_intrinsic_width(measurables, height),
            crate::IntrinsicKind::MaxWidth(height) => self.max_intrinsic_width(measurables, height),
            crate::IntrinsicKind::MinHeight(width) => self.min_intrinsic_height(measurables, width),
            crate::IntrinsicKind::MaxHeight(width) => self.max_intrinsic_height(measurables, width),
        };
        crate::HeldIntrinsic::exact(size, kind.cross())
    }
}

/// The size and explicit alignment lines produced by a measure policy.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Measurement {
    /// The size occupied by the measured layout.
    pub size: Size,
    /// Explicit baselines in this layout's coordinates; unspecified lines are inherited.
    pub alignment_lines: crate::AlignmentLines,
}

impl From<Size> for Measurement {
    fn from(size: Size) -> Self {
        Self {
            size,
            alignment_lines: crate::AlignmentLines::default(),
        }
    }
}

/// Result of a measurement operation.
#[derive(Clone, Debug)]
pub struct MeasureResult {
    /// The size the layout takes.
    pub size: Size,
    /// Explicit baselines in this layout's coordinates; unspecified lines are inherited.
    pub alignment_lines: crate::AlignmentLines,
    /// Where the children go.
    pub placements: Vec<Placement>,
}

impl MeasureResult {
    /// Creates a result from a size or a measurement that already has alignment lines.
    pub fn new(measurement: impl Into<Measurement>, placements: Vec<Placement>) -> Self {
        let measurement = measurement.into();
        Self {
            size: measurement.size,
            alignment_lines: measurement.alignment_lines,
            placements,
        }
    }

    /// Reports explicit lines relative to this layout's top edge.
    pub fn with_alignment_lines(mut self, alignment_lines: crate::AlignmentLines) -> Self {
        self.alignment_lines = alignment_lines;
        self
    }
}

/// Placement information for a measured child.
#[derive(Clone, Copy, Debug)]
pub struct Placement {
    /// The child placed.
    pub node_id: NodeId,
    /// Its left edge in the parent, in logical pixels.
    pub x: f32,
    /// Its top edge in the parent, in logical pixels.
    pub y: f32,
    /// Its draw order among its siblings: higher draws on top and takes a
    /// tap first. It adds to the child's `Modifier::z_index`, as the
    /// `zIndex` of Compose's `Placeable.place` does.
    pub z_index: f32,
}

impl Placement {
    /// `node_id` at `(x, y)` in the parent, drawn in `z_index` order.
    pub fn new(node_id: NodeId, x: f32, y: f32, z_index: f32) -> Self {
        Self {
            node_id,
            x,
            y,
            z_index,
        }
    }
}

/// Result of a layout modifier measurement operation.
///
/// Unlike `MeasureResult` which is for `MeasurePolicy` (multiple children),
/// this type is specifically for layout modifiers which wrap a single piece
/// of content and need to specify where that wrapped content should be placed.
#[derive(Clone, Copy, Debug)]
pub struct LayoutModifierMeasureResult {
    /// The size this modifier will occupy.
    pub size: Size,
    /// The offset at which to place the wrapped content relative to
    /// the top-left corner of this modifier's bounds.
    /// For example, PaddingNode returns (padding.left, padding.top) here
    /// to offset the child by the padding amount.
    pub placement_offset_x: f32,
    /// The vertical offset of the wrapped content, as `placement_offset_x`.
    pub placement_offset_y: f32,
    /// Explicit alignment lines. Unspecified lines are inherited from wrapped content.
    pub alignment_lines: crate::AlignmentLines,
}

impl LayoutModifierMeasureResult {
    /// A modifier of `size` that places its content at the offset.
    pub fn new(size: Size, placement_offset_x: f32, placement_offset_y: f32) -> Self {
        Self {
            size,
            placement_offset_x,
            placement_offset_y,
            alignment_lines: crate::AlignmentLines::default(),
        }
    }

    /// Creates a result with zero placement offset (wrapped content placed at 0,0).
    pub fn with_size(size: Size) -> Self {
        Self {
            size,
            placement_offset_x: 0.0,
            placement_offset_y: 0.0,
            alignment_lines: crate::AlignmentLines::default(),
        }
    }

    /// Overrides the wrapped content's alignment lines in this modifier's coordinates.
    pub fn with_alignment_lines(mut self, alignment_lines: crate::AlignmentLines) -> Self {
        self.alignment_lines = alignment_lines;
        self
    }
}
