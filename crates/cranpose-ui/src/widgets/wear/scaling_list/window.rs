// The rows of a measure of the list: each item composed into its slot and
// measured, and its place in the column.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{NodeId, SlotId};
use cranpose_foundation::lazy::LazyLayoutKey;
use cranpose_ui_layout::Constraints;

use super::{ItemHeights, WearItemTransform, WearScalingItem, WearScalingListInputs};
use crate::{
    density::Density,
    modifier::Modifier,
    round_scaling_list::PlacedRow,
    subcompose_layout::{SubcomposeChild, SubcomposeMeasureScope, SubcomposeMeasureScopeImpl},
};

/// One item's place in the column, once it has been composed and measured.
pub(super) struct WindowedRow {
    pub(super) index: usize,
    pub(super) roots: Vec<(NodeId, f32, f32)>,
    pub(super) top: f32,
    pub(super) height: f32,
    pub(super) placed: PlacedRow,
}

/// One item, composed into its slot and measured.
pub(super) struct MeasuredItem {
    pub(super) roots: Vec<(NodeId, f32, f32)>,
    pub(super) height: f32,
}

pub(super) fn compose_and_measure_item(
    scope: &mut SubcomposeMeasureScopeImpl<'_>,
    index: usize,
    inputs: &WearScalingListInputs,
    transforms: &Rc<RefCell<Vec<WearItemTransform>>>,
    heights: &Rc<RefCell<ItemHeights>>,
    density: &Density,
    child_constraints: Constraints,
) -> MeasuredItem {
    let transform = transforms
        .borrow()
        .get(index)
        .cloned()
        .unwrap_or_else(WearItemTransform::new);
    let strategy = inputs.spec.compositing_strategy;
    let item = inputs.content.items[index].clone();
    let key = match item.key {
        Some(key) => LazyLayoutKey::User(key),
        None => LazyLayoutKey::Index(index),
    };
    let slot_id = SlotId(key.to_slot_id());
    let identity = item.key.map(|_| key.to_slot_id());
    scope.update_content_type(slot_id, item.content_type);
    let content = Rc::clone(&item.content);
    let children = scope.subcompose_roots(slot_id, (), move || {
        let content = Rc::clone(&content);
        crate::lazy_item::ProvideLazyItemKey(identity, || {
            WearScalingItem(Modifier::empty(), transform.clone(), strategy, move || {
                content();
            });
        });
    });

    let mut roots = Vec::with_capacity(children.len());
    let mut stacked = 0.0f32;
    for child in children {
        let placeable = scope.measure(SubcomposeChild::new(child), child_constraints);
        roots.push((placeable.node_id(), stacked, placeable.width()));
        stacked += placeable.height();
    }
    let height = density.ceil(stacked);
    heights.borrow_mut().record(index, height);
    MeasuredItem { roots, height }
}
