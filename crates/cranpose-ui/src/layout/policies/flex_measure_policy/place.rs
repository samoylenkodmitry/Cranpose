use cranpose_ui_graphics::{
    float::{at_most, is_finite_positive},
    whole,
};
use cranpose_ui_layout::Axis;

use super::{CrossAxisAlignment, FlexMeasurePolicy, SMALL_FLEX_CHILDREN, direct::PlacementSink};
use crate::layout::{
    core::{Arrangement, LinearArrangement},
    policies::{
        pixel_grid::PixelGrid,
        spare_flex_lists::{ChildCrossPlacement, FlexMeasuredChild},
    },
};

#[derive(Clone, Copy)]
enum CrossOrigin {
    Direct,
    Centered {
        container_cross: f32,
        container_cross_px: f32,
    },
    End {
        container_cross: f32,
        container_cross_px: f32,
    },
    Aligned((f32, f32, f32)),
}

#[derive(Clone, Copy)]
pub(super) enum CrossPlacementHint {
    Uniform(CrossAxisAlignment),
    General,
}

#[inline]
pub(super) fn snapped_cross_offset(
    alignment: CrossAxisAlignment,
    child_cross: f32,
    (container_cross, container_cross_px): (f32, f32),
    grid: PixelGrid,
) -> f32 {
    match alignment {
        CrossAxisAlignment::Start => 0.0,
        CrossAxisAlignment::Center => {
            if child_cross.to_bits() == container_cross.to_bits() {
                0.0
            } else {
                grid.px_to_dp_snapped(whole::floor(
                    (container_cross_px - grid.to_px_snapped(child_cross)) * 0.5 + 0.5,
                ))
            }
        }
        CrossAxisAlignment::End => {
            if child_cross.to_bits() == container_cross.to_bits() {
                0.0
            } else {
                grid.px_to_dp_snapped(whole::floor(
                    (container_cross_px - grid.to_px_snapped(child_cross)) + 0.5,
                ))
            }
        }
    }
}

#[cold]
#[inline(never)]
pub(super) fn unsnapped_cross_offset(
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
    reason = "flex child placement lives in place.rs"
)]
impl FlexMeasurePolicy {
    #[inline(never)]
    fn push_child_placement<T: PlacementSink>(
        &self,
        (index, child): (usize, &FlexMeasuredChild),
        main_pos: f32,
        (container_cross, before_baseline, container_width): (f32, f32, f32),
        sink: &mut T,
    ) {
        let cross_pos = self.cross_axis_position(child, container_cross, before_baseline);
        let (x, y, child_width) = match self.axis {
            Axis::Horizontal => (main_pos, cross_pos, child.main),
            Axis::Vertical => (cross_pos, main_pos, child.cross),
        };
        let x = self
            .layout_direction
            .place_x(x, container_width, child_width);
        sink.place(index, child.node_id, x, y);
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn push_simple_placement<T: PlacementSink>(
        &self,
        (index, child): (usize, &FlexMeasuredChild),
        main_pos: f32,
        grid: PixelGrid,
        cross_origin: CrossOrigin,
        sink: &mut T,
    ) {
        let cross_pos = match cross_origin {
            CrossOrigin::Direct => 0.0,
            CrossOrigin::Centered {
                container_cross,
                container_cross_px,
            } => snapped_cross_offset(
                CrossAxisAlignment::Center,
                child.cross,
                (container_cross, container_cross_px),
                grid,
            ),
            CrossOrigin::End {
                container_cross,
                container_cross_px,
            } => snapped_cross_offset(
                CrossAxisAlignment::End,
                child.cross,
                (container_cross, container_cross_px),
                grid,
            ),
            CrossOrigin::Aligned(cross_bounds) => {
                self.push_child_placement((index, child), main_pos, cross_bounds, sink);
                return;
            }
        };
        let (x, y) = match self.axis {
            Axis::Horizontal => (main_pos, cross_pos),
            Axis::Vertical => (cross_pos, main_pos),
        };
        sink.place(index, child.node_id, x, y);
    }

    pub(super) fn try_place_simple<T: PlacementSink>(
        &self,
        arrangement: LinearArrangement,
        (grid, spacing_px): (PixelGrid, f32),
        (container_main, container_cross, before_baseline): (f32, f32, f32),
        children: &[FlexMeasuredChild],
        child_cross_align: CrossPlacementHint,
        sink: &mut T,
    ) -> bool {
        if !grid.is_snapped() {
            return false;
        }
        let cross_origin = if !self.layout_direction.is_rtl()
            && container_cross.is_finite()
            && let CrossPlacementHint::Uniform(alignment) = child_cross_align
        {
            match alignment {
                CrossAxisAlignment::Start => CrossOrigin::Direct,
                CrossAxisAlignment::Center => CrossOrigin::Centered {
                    container_cross,
                    container_cross_px: grid.to_px_snapped(container_cross),
                },
                CrossAxisAlignment::End => CrossOrigin::End {
                    container_cross,
                    container_cross_px: grid.to_px_snapped(container_cross),
                },
            }
        } else {
            let container_width = match self.axis {
                Axis::Horizontal => container_main,
                Axis::Vertical => container_cross,
            };
            CrossOrigin::Aligned((container_cross, before_baseline, container_width))
        };

        match arrangement {
            LinearArrangement::Start => {
                sink.reserve(children.len());
                if let Some((first, rest)) = children.split_first() {
                    self.push_simple_placement((0, first), 0.0, grid, cross_origin, sink);
                    let mut cursor_px = 0.0_f32;
                    let mut prev_main = first.main;
                    for (offset, child) in rest.iter().enumerate() {
                        cursor_px += grid.to_px_snapped(prev_main);
                        let pos_px = if cursor_px < whole::WHOLE_FROM {
                            cursor_px
                        } else {
                            whole::floor(cursor_px + 0.5)
                        };
                        self.push_simple_placement(
                            (offset + 1, child),
                            grid.px_to_dp_snapped(pos_px),
                            grid,
                            cross_origin,
                            sink,
                        );
                        prev_main = child.main;
                    }
                }
                true
            }
            LinearArrangement::SpacedBy(_) => {
                sink.reserve(children.len());
                let last = children.len().saturating_sub(1);
                let total_px = grid.to_px_snapped(container_main);
                let mut occupied_px = 0.0_f32;
                for (index, child) in children.iter().enumerate() {
                    let size_px = grid.to_px_snapped(child.main);
                    let pos_px = at_most(total_px - size_px, occupied_px);
                    if index < last {
                        let end_px = pos_px + size_px;
                        occupied_px = end_px + at_most(total_px - end_px, spacing_px);
                    }
                    self.push_simple_placement(
                        (index, child),
                        grid.px_to_dp_snapped(pos_px),
                        grid,
                        cross_origin,
                        sink,
                    );
                }
                true
            }
            _ => false,
        }
    }

    pub(super) fn place_arranged<T: PlacementSink>(
        &self,
        arrangement: LinearArrangement,
        (container_main, container_cross, before_baseline, container_width): (f32, f32, f32, f32),
        children: &[FlexMeasuredChild],
        (main_sizes, main_positions): (&mut [f32], &mut [f32]),
        sink: &mut T,
    ) {
        for (dst, child) in main_sizes.iter_mut().zip(children) {
            *dst = child.main;
        }
        arrangement.arrange(self.density, container_main, main_sizes, main_positions);
        sink.reserve(children.len());
        for (index, (child, &main_pos)) in children.iter().zip(main_positions.iter()).enumerate() {
            self.push_child_placement(
                (index, child),
                main_pos,
                (container_cross, before_baseline, container_width),
                sink,
            );
        }
    }

    #[inline(never)]
    pub(super) fn place_arranged_small<T: PlacementSink>(
        &self,
        arrangement: LinearArrangement,
        container_bounds: (f32, f32, f32, f32),
        children: &[FlexMeasuredChild],
        sink: &mut T,
    ) {
        let mut main_sizes = [0.0_f32; SMALL_FLEX_CHILDREN];
        let mut main_positions = [0.0_f32; SMALL_FLEX_CHILDREN];
        let count = children.len();
        self.place_arranged(
            arrangement,
            container_bounds,
            children,
            (&mut main_sizes[..count], &mut main_positions[..count]),
            sink,
        );
    }

    #[inline]
    fn cross_axis_position(
        &self,
        child: &FlexMeasuredChild,
        container_cross: f32,
        before_baseline: f32,
    ) -> f32 {
        let alignment = match child.cross_placement {
            ChildCrossPlacement::Baseline(baseline) => return before_baseline - baseline,
            ChildCrossPlacement::BaselineNone => return 0.0,
            ChildCrossPlacement::Start => CrossAxisAlignment::Start,
            ChildCrossPlacement::Center => CrossAxisAlignment::Center,
            ChildCrossPlacement::End => CrossAxisAlignment::End,
        };
        if (alignment == CrossAxisAlignment::Start
            || child.cross.to_bits() == container_cross.to_bits())
            && container_cross.is_finite()
            && child.cross.is_finite()
            && is_finite_positive(self.density)
        {
            return 0.0;
        }
        alignment.align(container_cross, child.cross, self.density)
    }
}
