use cranpose_foundation::lazy::LazyListMeasuredItem;
use cranpose_ui_layout::LinearArrangement;
use smallvec::SmallVec;

use super::{LazyFrame, LazyListLayoutConfig};
use crate::subcompose_layout::Placement;

pub(super) fn push_lazy_list_placements(
    placements: &mut Vec<Placement>,
    density: f32,
    visible_items: &[LazyListMeasuredItem],
    items_count: usize,
    frame: &LazyFrame,
    viewport_size: f32,
    layout_config: &LazyListLayoutConfig,
) {
    use cranpose_ui_layout::Arrangement;

    let axis = frame.axis;
    let config = &layout_config.measure;

    placements.clear();
    placements.reserve(
        visible_items
            .iter()
            .map(|item| item.roots.node_ids.len())
            .sum(),
    );

    let arrangement = if axis.is_vertical() {
        config
            .vertical_arrangement
            .unwrap_or(LinearArrangement::Start)
    } else {
        config
            .horizontal_arrangement
            .unwrap_or(LinearArrangement::Start)
    };

    // `LinearArrangement::Start` is the spec default and matches sequential
    // placement from the reverse edge when `reverse_layout` is true; an
    // explicit `SpacedBy` aligns to visual start under reverse layout as
    // Compose's `Arrangement.spacedBy` does.
    let needs_arrangement = match arrangement {
        LinearArrangement::Start => false,
        LinearArrangement::SpacedBy(_) => config.reverse_layout,
        _ => true,
    };
    let available_main_axis =
        (viewport_size - config.before_content_padding - config.after_content_padding).max(0.0);
    let should_apply_arrangement = needs_arrangement && visible_items.len() == items_count && {
        let total_item_size: f32 = visible_items.iter().map(|i| i.main_axis_size).sum::<f32>()
            + (items_count.saturating_sub(1) as f32) * config.spacing;
        total_item_size < available_main_axis
    };

    if should_apply_arrangement {
        let content_start = if config.reverse_layout {
            config.after_content_padding
        } else {
            config.before_content_padding
        };

        let sizes: SmallVec<[f32; 32]> = if config.reverse_layout {
            visible_items
                .iter()
                .rev()
                .map(|i| i.main_axis_size)
                .collect()
        } else {
            visible_items.iter().map(|i| i.main_axis_size).collect()
        };
        let mut positions: SmallVec<[f32; 32]> = SmallVec::from_elem(0.0, sizes.len());
        arrangement.arrange(density, available_main_axis, &sizes, &mut positions);
        if config.reverse_layout {
            positions.reverse();
        }

        for (item, &pos) in visible_items.iter().zip(positions.iter()) {
            push_lazy_item_placements(
                placements,
                item,
                content_start + pos,
                frame,
                viewport_size,
                layout_config,
            );
        }
    } else {
        for item in visible_items {
            let start = if config.reverse_layout {
                viewport_size - item.offset - item.main_axis_size
            } else {
                item.offset
            };
            push_lazy_item_placements(placements, item, start, frame, viewport_size, layout_config);
        }
    }
}

fn push_lazy_item_placements(
    placements: &mut Vec<Placement>,
    item: &LazyListMeasuredItem,
    start: f32,
    frame: &LazyFrame,
    viewport_size: f32,
    layout_config: &LazyListLayoutConfig,
) {
    let (axis, cross_axis_size) = (frame.axis, frame.cross_axis_size);
    let config = &layout_config.measure;
    let (cross_start, cross_end) = layout_config.cross_padding;
    for (index, (&node_id, &offset)) in item
        .roots
        .node_ids
        .iter()
        .zip(&item.roots.child_offsets)
        .enumerate()
    {
        let main = start + offset;
        let cell = item.child_cross_offsets.get(index).copied().unwrap_or(0.0);
        let (mut x, y) = if axis.is_vertical() {
            (cross_start + cell, main)
        } else {
            (main, cross_start + cell)
        };
        if config.is_rtl {
            x = if axis.is_vertical() {
                cross_axis_size
                    - cross_end
                    - cell
                    - item
                        .roots
                        .child_cross_axis_sizes
                        .get(index)
                        .copied()
                        .unwrap_or(item.cross_axis_size)
            } else {
                let extent = item
                    .child_main_sizes
                    .get(index)
                    .copied()
                    .unwrap_or_else(|| {
                        item.roots
                            .child_offsets
                            .get(index + 1)
                            .copied()
                            .unwrap_or(item.main_axis_size)
                            - offset
                    });
                viewport_size - x - extent
            };
        }
        placements.push(Placement::new(node_id, x, y, 0.0));
    }
}

pub(super) fn apply_overscroll_bounce(
    placements: &mut [Placement],
    axis: cranpose_ui_layout::Axis,
    config: &cranpose_foundation::lazy::LazyListMeasureConfig,
    overscroll_offset: f32,
) {
    let reverse_scrolling = if axis.is_vertical() {
        config.reverse_layout
    } else {
        config.reverse_layout ^ config.is_rtl
    };
    let bounce = if reverse_scrolling {
        -overscroll_offset
    } else {
        overscroll_offset
    };
    for placement in placements.iter_mut() {
        if axis.is_vertical() {
            placement.y += bounce;
        } else {
            placement.x += bounce;
        }
    }
}
