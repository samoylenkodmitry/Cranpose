use cranpose_ui_layout::{
    Constraints, MeasurePolicy, MeasureResult, MeasureScope, ParentData, Placement,
};
use smallvec::SmallVec;

use super::empty_measure_policy::empty_layout_hold;
use crate::layout::core::{Alignment, Measurables};

/// MeasurePolicy for Box layout - overlays children according to alignment.
#[derive(Clone, Debug, PartialEq)]
pub struct BoxMeasurePolicy {
    /// Where children sit inside the box when they are smaller than it.
    pub content_alignment: Alignment,
    /// Whether the box's minimum constraints pass on to its children. When `false`, children may
    /// measure smaller than the box's minimum size.
    pub propagate_min_constraints: bool,
    /// Direction used to resolve start and end alignment.
    pub layout_direction: crate::LayoutDirection,
}

#[inline]
fn place_in_box(
    alignment: Alignment,
    direction: crate::LayoutDirection,
    density: f32,
    (width, height): (f32, f32),
    (child_width, child_height): (f32, f32),
) -> (f32, f32) {
    let x = alignment.horizontal.align(width, child_width, density);
    let x = direction.place_x(x, width, child_width);
    let y = alignment.vertical.align(height, child_height, density);
    (x, y)
}

impl BoxMeasurePolicy {
    /// Creates a policy that places children by `content_alignment` in a left-to-right layout
    /// direction.
    pub fn new(content_alignment: Alignment, propagate_min_constraints: bool) -> Self {
        Self {
            content_alignment,
            propagate_min_constraints,
            layout_direction: crate::LayoutDirection::Ltr,
        }
    }

    #[inline]
    fn write_box_hold(
        &self,
        measurables: Measurables<'_>,
        constraints: Constraints,
        size: crate::modifier::Size,
        largest: crate::modifier::Size,
        hold: Option<&mut Option<cranpose_ui_layout::ConstraintsHold>>,
    ) {
        if let Some(out_hold) = hold {
            *out_hold = if size == largest {
                self.measure_hold(measurables, constraints, size)
            } else {
                debug_assert!(
                    self.measure_hold(measurables, constraints, size).is_none(),
                    "BoxMeasurePolicy skipped a non-None measure_hold"
                );
                None
            };
        }
    }

    #[inline(never)]
    fn measure_many_into(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        child_constraints: Constraints,
        (placements, hold): (
            &mut Vec<Placement>,
            Option<&mut Option<cranpose_ui_layout::ConstraintsHold>>,
        ),
    ) -> cranpose_ui_layout::Measurement {
        let mut max_width = 0.0_f32;
        let mut max_height = 0.0_f32;
        let mut placeables: SmallVec<[(cranpose_core::NodeId, f32, f32, Alignment); 8]> =
            SmallVec::new();

        for measurable in measurables {
            let placeable = measurable.measure(child_constraints);
            let child_width = placeable.width();
            let child_height = placeable.height();
            max_width = max_width.max(child_width);
            max_height = max_height.max(child_height);
            let alignment = measurable
                .parent_data()
                .box_alignment
                .unwrap_or(self.content_alignment);
            placeables.push((placeable.node_id(), child_width, child_height, alignment));
        }

        let width = max_width.clamp(constraints.min_width, constraints.max_width);
        let height = max_height.clamp(constraints.min_height, constraints.max_height);
        let density = scope.density();

        placements.reserve(placeables.len());
        for &(node_id, child_width, child_height, alignment) in &placeables {
            let (x, y) = place_in_box(
                alignment,
                self.layout_direction,
                density,
                (width, height),
                (child_width, child_height),
            );
            placements.push(Placement::new(node_id, x, y, 0.0));
        }

        let size = crate::modifier::Size { width, height };
        self.write_box_hold(
            measurables,
            constraints,
            size,
            crate::modifier::Size {
                width: max_width,
                height: max_height,
            },
            hold,
        );
        size.into()
    }

    fn measure_box_into(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
        hold: Option<&mut Option<cranpose_ui_layout::ConstraintsHold>>,
    ) -> cranpose_ui_layout::Measurement {
        placements.clear();
        let count = measurables.len();
        if count == 0 {
            let (width, height) = constraints.constrain(0.0, 0.0);
            let size = crate::modifier::Size { width, height };
            if let Some(out_hold) = hold {
                *out_hold = empty_layout_hold(constraints, size);
            }
            return size.into();
        }
        let child_constraints = if self.propagate_min_constraints {
            constraints
        } else {
            Constraints {
                min_width: 0.0,
                max_width: constraints.max_width,
                min_height: 0.0,
                max_height: constraints.max_height,
            }
        };
        if count == 1 {
            let child = measurables.at(0);
            let placeable = child.measure(child_constraints);
            let child_width = placeable.width();
            let child_height = placeable.height();
            let largest_width = 0.0_f32.max(child_width);
            let largest_height = 0.0_f32.max(child_height);
            let width = largest_width.clamp(constraints.min_width, constraints.max_width);
            let height = largest_height.clamp(constraints.min_height, constraints.max_height);
            let alignment = child
                .parent_data()
                .box_alignment
                .unwrap_or(self.content_alignment);
            let (x, y) = place_in_box(
                alignment,
                self.layout_direction,
                scope.density(),
                (width, height),
                (child_width, child_height),
            );
            placements.push(Placement::new(placeable.node_id(), x, y, 0.0));
            let size = crate::modifier::Size { width, height };
            self.write_box_hold(
                measurables,
                constraints,
                size,
                crate::modifier::Size {
                    width: largest_width,
                    height: largest_height,
                },
                hold,
            );
            return size.into();
        }

        self.measure_many_into(
            scope,
            measurables,
            constraints,
            child_constraints,
            (placements, hold),
        )
    }
}

impl MeasurePolicy for BoxMeasurePolicy {
    fn measure(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let mut placements = Vec::new();
        let measurement = self.measure_into(scope, measurables, constraints, &mut placements);
        MeasureResult::new(measurement, placements)
    }

    /// A box holds while every child holds under the constraints it hands
    /// on and the largest child, which sizes the box, still fits.
    fn measure_hold(
        &self,
        measurables: Measurables<'_>,
        constraints: Constraints,
        size: crate::modifier::Size,
    ) -> Option<cranpose_ui_layout::ConstraintsHold> {
        if measurables.is_empty() {
            return empty_layout_hold(constraints, size);
        }
        let mut width = cranpose_ui_layout::BoundRange::ANY;
        let mut height = cranpose_ui_layout::BoundRange::ANY;
        let mut held = cranpose_ui_layout::ConstraintsHold::sized(size.width, size.height);
        let mut largest = crate::modifier::Size::default();
        for measurable in measurables {
            let (child, hold) = measurable.measured_hold()?;
            if self.propagate_min_constraints {
                held = held.intersect(hold)?;
            } else {
                width = width.intersect(hold.width.max)?;
                height = height.intersect(hold.height.max)?;
            }
            largest.width = largest.width.max(child.width);
            largest.height = largest.height.max(child.height);
        }
        // Bounds that cut or stretched the box size it from themselves.
        if size != largest {
            return None;
        }
        held.width.max = held.width.max.intersect(width)?;
        held.height.max = held.height.max.intersect(height)?;
        Some(held)
    }

    /// A box reads only where each child aligns.
    fn reads_parent_data_change(&self, before: &ParentData, after: &ParentData) -> bool {
        before.box_alignment != after.box_alignment
    }

    /// A box whose constraints fix its size places a child at its top start
    /// at the origin, whatever the child's size.
    fn ignores_child_sizes(&self, measurables: Measurables<'_>, constraints: Constraints) -> bool {
        constraints.min_width == constraints.max_width
            && constraints.min_height == constraints.max_height
            && !self.layout_direction.is_rtl()
            && measurables.iter().all(|measurable| {
                measurable
                    .parent_data()
                    .box_alignment
                    .unwrap_or(self.content_alignment)
                    == Alignment::TOP_START
            })
    }

    fn measure_into(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
    ) -> cranpose_ui_layout::Measurement {
        self.measure_box_into(scope, measurables, constraints, placements, None)
    }

    fn measure_into_with_hold(
        &self,
        scope: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
        placements: &mut Vec<Placement>,
        hold: &mut Option<cranpose_ui_layout::ConstraintsHold>,
    ) -> cranpose_ui_layout::Measurement {
        self.measure_box_into(scope, measurables, constraints, placements, Some(hold))
    }

    fn min_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        measurables
            .iter()
            .map(|m| m.min_intrinsic_width(height))
            .fold(0.0, f32::max)
    }

    fn max_intrinsic_width(&self, measurables: Measurables<'_>, height: f32) -> f32 {
        measurables
            .iter()
            .map(|m| m.max_intrinsic_width(height))
            .fold(0.0, f32::max)
    }

    fn min_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        measurables
            .iter()
            .map(|m| m.min_intrinsic_height(width))
            .fold(0.0, f32::max)
    }

    fn max_intrinsic_height(&self, measurables: Measurables<'_>, width: f32) -> f32 {
        measurables
            .iter()
            .map(|m| m.max_intrinsic_height(width))
            .fold(0.0, f32::max)
    }

    fn intrinsic_range(
        &self,
        measurables: Measurables<'_>,
        kind: cranpose_ui_layout::IntrinsicKind,
    ) -> cranpose_ui_layout::HeldIntrinsic {
        use cranpose_ui_layout::{BoundRange, HeldIntrinsic};
        if measurables.is_empty() {
            return HeldIntrinsic::any(0.0);
        }
        let mut best = 0.0_f32;
        let mut range = Some(BoundRange::ANY);
        for child in measurables {
            let held = child.intrinsic_range(kind);
            best = best.max(held.size);
            range = range.and_then(|current| current.intersect(held.range));
        }
        let range = range
            .filter(|r| r.contains(kind.cross()))
            .unwrap_or_else(|| BoundRange::exactly(kind.cross()));
        HeldIntrinsic { size: best, range }
    }
}
