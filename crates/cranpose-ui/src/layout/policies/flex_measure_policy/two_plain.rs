use std::rc::Rc;

use cranpose_ui_graphics::{
    float::{at_least, at_most},
    whole,
};
use cranpose_ui_layout::{Axis, Constraints};

use super::{
    CrossAxisAlignment, FlexMeasurePolicy,
    direct::{DirectFlexMeasurement, DirectFlexParent},
    place::snapped_cross_offset_scaled,
};
use crate::{
    layout::{
        core::LinearArrangement, direct_chain::AskHold,
        layout_child_measurable::ChildMeasurableList, modifier_chain_measure::Outcome,
        policies::pixel_grid::PixelGrid,
    },
    modifier::Size,
    widgets::nodes::{LayoutParts, MeasuredHold},
};

#[cold]
#[inline(never)]
fn unsnapped_cross_offset(
    alignment: CrossAxisAlignment,
    child_cross: f32,
    container_cross: f32,
) -> f32 {
    let available = container_cross - child_cross;
    match alignment {
        CrossAxisAlignment::Start => 0.0,
        CrossAxisAlignment::Center => available * 0.5,
        CrossAxisAlignment::End => available,
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the measure of two plain children lives in two_plain.rs"
)]
impl FlexMeasurePolicy {
    // Straight-line measure and settlement for two plain unweighted children
    // (no flex parent data, LTR, snapped pixel grid, `Start` or `SpacedBy`),
    // avoiding the `FlexMeasuredChild` stack array and placement loops.
    #[inline]
    pub(super) fn measure_two_plain(
        &self,
        direct: &DirectFlexParent<'_>,
        [first, second]: [&Rc<LayoutParts>; 2],
        grid: PixelGrid,
        constraints: Constraints,
        ask_hold: AskHold,
        out_hold: &mut MeasuredHold,
    ) -> DirectFlexMeasurement {
        let bounds = self.get_axis_constraints(constraints);
        let (spacing_px, spacing) = self.resolve_spacing(grid);
        let main_bounded = bounds.1.is_finite();
        let avail0 = if main_bounded {
            at_least(bounds.1, 0.0)
        } else {
            bounds.1
        };
        let (_, s0) =
            direct.measure_child_size(first, self.make_constraints(0.0, avail0, 0.0, bounds.3));
        let (m0, cr0) = (
            self.get_main_axis_size(s0.width, s0.height),
            self.get_cross_axis_size(s0.width, s0.height),
        );
        let spacing_after0 = if main_bounded {
            at_least(at_most(avail0 - m0, spacing), 0.0)
        } else {
            spacing
        };
        let fixed_space = m0 + spacing_after0;
        let avail1 = if main_bounded {
            at_least(bounds.1 - fixed_space, 0.0)
        } else {
            bounds.1
        };
        let (_, s1) =
            direct.measure_child_size(second, self.make_constraints(0.0, avail1, 0.0, bounds.3));
        let (m1, cr1) = (
            self.get_main_axis_size(s1.width, s1.height),
            self.get_cross_axis_size(s1.width, s1.height),
        );
        let total_main = (m0 + m1) + spacing;
        let max_cross_size = at_least(cr1, at_least(cr0, 0.0));
        let (arrangement, container, size) =
            self.resolve_container(bounds, (total_main, max_cross_size, 0.0, 0.0));
        if direct.is_discarded() {
            return DirectFlexMeasurement {
                size,
                outcome: Outcome::Discarded,
            };
        }
        if ask_hold == AskHold::Compute {
            let actual = Size {
                width: container.0,
                height: container.1,
            };
            let natural = Size {
                width: total_main,
                height: max_cross_size,
            };
            *out_hold = if actual == natural {
                if main_bounded
                    && bounds.1 >= 0.0
                    && m0 >= 0.0
                    && m1 >= 0.0
                    && cr0 >= 0.0
                    && cr1 >= 0.0
                    && bounds.1 - m0 >= spacing
                    && bounds.1 - fixed_space >= m1
                    && fixed_space + m1 <= total_main
                    && first.cache().has_sized_hold()
                    && second.cache().has_sized_hold()
                {
                    MeasuredHold::Sized
                } else if let (Some(r0), Some(r1)) = (
                    direct.measured_max_ranges_of(first),
                    direct.measured_max_ranges_of(second),
                ) {
                    self.measure_hold_for_two([r0, r1], [m0, m1], (bounds.1, spacing), size)
                } else {
                    MeasuredHold::None
                }
            } else {
                MeasuredHold::None
            };
        }
        self.place_two_plain(
            direct,
            [first, second],
            arrangement,
            (grid, spacing_px, container.0, container.1),
            ([m0, m1], [cr0, cr1]),
        );
        direct.finish_z_index();
        DirectFlexMeasurement {
            size,
            outcome: Outcome::Stands,
        }
    }

    #[inline]
    fn place_two_plain(
        &self,
        direct: &DirectFlexParent<'_>,
        [first, second]: [&Rc<LayoutParts>; 2],
        arrangement: LinearArrangement,
        (grid, spacing_px, container_main, container_cross): (PixelGrid, f32, f32, f32),
        ([m0, m1], [cr0, cr1]): ([f32; 2], [f32; 2]),
    ) {
        let (p0_main, p1_main) = match arrangement {
            LinearArrangement::Start => {
                let cursor_px = grid.to_px_snapped(m0);
                let pos1_px = if cursor_px < whole::WHOLE_FROM {
                    cursor_px
                } else {
                    whole::floor(cursor_px + 0.5)
                };
                (0.0, grid.px_to_dp_snapped(pos1_px))
            }
            LinearArrangement::SpacedBy(_) => {
                let total_px = grid.to_px_snapped(container_main);
                let s0_px = grid.to_px_snapped(m0);
                let pos0_px = at_most(total_px - s0_px, 0.0);
                let end0_px = pos0_px + s0_px;
                let occ1_px = end0_px + at_most(total_px - end0_px, spacing_px);
                let s1_px = grid.to_px_snapped(m1);
                let pos1_px = at_most(total_px - s1_px, occ1_px);
                (
                    grid.px_to_dp_snapped(pos0_px),
                    grid.px_to_dp_snapped(pos1_px),
                )
            }
            _ => unreachable!("measure_two_plain only accepts Start or SpacedBy"),
        };
        let (p0_cross, p1_cross) = if self.cross_axis_alignment == CrossAxisAlignment::Start {
            (0.0, 0.0)
        } else if container_cross.is_finite() && (cr0 * 0.0 + cr1 * 0.0) == 0.0 {
            let container_cross_px = grid.to_px_snapped(container_cross);
            let scale = if self.cross_axis_alignment == CrossAxisAlignment::Center {
                0.5
            } else {
                1.0
            };
            (
                snapped_cross_offset_scaled(
                    cr0,
                    (container_cross, container_cross_px),
                    grid,
                    scale,
                ),
                snapped_cross_offset_scaled(
                    cr1,
                    (container_cross, container_cross_px),
                    grid,
                    scale,
                ),
            )
        } else {
            (
                unsnapped_cross_offset(self.cross_axis_alignment, cr0, container_cross),
                unsnapped_cross_offset(self.cross_axis_alignment, cr1, container_cross),
            )
        };
        let (p0, p1) = match self.axis {
            Axis::Horizontal => ((p0_main, p0_cross), (p1_main, p1_cross)),
            Axis::Vertical => ((p0_cross, p0_main), (p1_cross, p1_main)),
        };
        direct.place_child_parts(first, p0.0, p0.1);
        direct.place_child_parts(second, p1.0, p1.1);
    }

    #[inline]
    pub(super) fn two_plain_grid(
        &self,
        first: &LayoutParts,
        second: &LayoutParts,
    ) -> Option<PixelGrid> {
        if self.layout_direction.is_rtl()
            || !matches!(
                self.main_axis_arrangement,
                LinearArrangement::Start | LinearArrangement::SpacedBy(_)
            )
            || !ChildMeasurableList::has_no_flex_parent_data(first)
            || !ChildMeasurableList::has_no_flex_parent_data(second)
        {
            return None;
        }
        let grid = PixelGrid::new(self.density);
        grid.is_snapped().then_some(grid)
    }
}
