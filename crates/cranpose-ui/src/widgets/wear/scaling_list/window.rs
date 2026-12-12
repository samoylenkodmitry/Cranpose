// The rows of a measure of the list: each item composed into its slot and
// measured, and its place in the column.

use std::{cell::RefCell, ops::Range, rc::Rc};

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
    // The item's roots in the window's list of roots.
    pub(super) roots: Range<usize>,
    pub(super) top: f32,
    pub(super) height: f32,
    pub(super) placed: PlacedRow,
}

// The rows a measure of the list composed, and the roots of all of them in
// one list: the list keeps both across its measures, which then take no
// room of their own.
#[derive(Default)]
pub(super) struct Window {
    pub(super) rows: Vec<WindowedRow>,
    pub(super) roots: Vec<(NodeId, f32, f32)>,
}

// What a measure of the list measures each item with.
pub(super) struct ItemMeasure<'a> {
    pub(super) inputs: &'a WearScalingListInputs,
    pub(super) transforms: &'a Rc<RefCell<Vec<WearItemTransform>>>,
    pub(super) heights: &'a Rc<RefCell<ItemHeights>>,
    pub(super) density: Density,
    pub(super) child_constraints: Constraints,
}

/// One item, composed into its slot and measured.
pub(super) struct MeasuredItem {
    pub(super) roots: Range<usize>,
    pub(super) height: f32,
}

impl Window {
    // Empties the window for a measure.
    pub(super) fn clear(&mut self) {
        self.rows.clear();
        self.roots.clear();
    }

    // Composes item `index` into its slot and measures it, keeping its roots.
    pub(super) fn measure_item(
        &mut self,
        scope: &mut SubcomposeMeasureScopeImpl<'_>,
        measure: &ItemMeasure<'_>,
        index: usize,
    ) -> MeasuredItem {
        let transform = measure
            .transforms
            .borrow()
            .get(index)
            .cloned()
            .unwrap_or_else(WearItemTransform::new);
        let strategy = measure.inputs.spec.compositing_strategy;
        let item = measure.inputs.content.items[index].clone();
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

        let start = self.roots.len();
        let mut stacked = 0.0f32;
        for child in children {
            let placeable = scope.measure(SubcomposeChild::new(child), measure.child_constraints);
            self.roots
                .push((placeable.node_id(), stacked, placeable.width()));
            stacked += placeable.height();
        }
        let height = measure.density.ceil(stacked);
        measure.heights.borrow_mut().record(index, height);
        MeasuredItem {
            roots: start..self.roots.len(),
            height,
        }
    }
}
