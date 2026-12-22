//! What a layout node keeps between its measures: its modifier coordinators
//! and its measure policy.

use std::cell::RefCell;

use cranpose_ui_layout::{Constraints, MeasurePolicy, ParentData};

use super::{ModifierChainInputs, SubcomposeChainPlan, coordinator_chain::CoordinatorChain};
use crate::{
    modifier::{Rect as GeometryRect, SharedParentData, Size},
    widgets::{
        held_policy::StoredMeasurePolicy,
        nodes::{
            ChildSpan, LayoutNode, LayoutReadGuard, PartsIndex, PartsRef,
            debug_assert_layout_read_guard, decode_entry,
        },
    },
};

#[derive(Clone, Copy)]
pub(super) struct ParentDataRecord {
    pub(super) bound_frame: bool,
    pub(super) bound_key: Option<PartsIndex>,
}

impl ParentDataRecord {
    #[inline]
    pub(super) fn reads_parent_data_change(
        self,
        runtime_state: &RefCell<LayoutRuntimeState>,
        data: &SharedParentData,
    ) -> bool {
        if !self.bound_frame {
            return true;
        }
        let Some(key) = self.bound_key else {
            if !data.is_some() {
                return false;
            }
            return Self::reads_default_parent_data_change(runtime_state, data);
        };
        Self::reads_bound_parent_data_change(key, runtime_state, data)
    }

    #[cold]
    #[inline(never)]
    fn reads_default_parent_data_change(
        runtime_state: &RefCell<LayoutRuntimeState>,
        data: &SharedParentData,
    ) -> bool {
        let _guard = LayoutReadGuard::enter();
        let default_data = ParentData::default();
        LayoutRuntimeState::with_measure_policy(runtime_state, |policy| {
            data.read(|data| policy.reads_parent_data_change(&default_data, data))
        })
    }

    #[cold]
    #[inline(never)]
    fn reads_bound_parent_data_change(
        key: PartsIndex,
        runtime_state: &RefCell<LayoutRuntimeState>,
        data: &SharedParentData,
    ) -> bool {
        let _guard = LayoutReadGuard::enter();
        let bound = crate::thread_state::with_state(|state| {
            let map = state.child_parent_data.borrow();
            match map.get(&key) {
                None if !data.is_some() => Ok(()),
                Some(held) if held.same(data) => Ok(()),
                other => Err(other.cloned()),
            }
        });
        let Err(bound) = bound else {
            return false;
        };
        let default_data = ParentData::default();
        let before = bound
            .as_ref()
            .and_then(SharedParentData::as_ref)
            .unwrap_or(&default_data);
        let changed = LayoutRuntimeState::with_measure_policy(runtime_state, |policy| {
            data.read(|after| policy.reads_parent_data_change(before, after))
        });
        drop(bound);
        changed
    }
}

pub(super) enum NextLayoutChild {
    End,
    Stale,
    Refuse,
    Dirty {
        child_id: cranpose_core::NodeId,
        constraints: Constraints,
        parent_data: ParentDataRecord,
    },
}

pub(crate) struct LayoutRuntimeState {
    pub(crate) coordinator_chain: CoordinatorChain,
    pub(crate) measure_policy: StoredMeasurePolicy,
}

const _: () = assert!(
    size_of::<LayoutRuntimeState>() <= 40,
    "LayoutRuntimeState stays at most 40 B"
);

impl LayoutRuntimeState {
    pub(crate) fn new(measure_policy: StoredMeasurePolicy) -> Self {
        Self {
            coordinator_chain: CoordinatorChain::default(),
            measure_policy,
        }
    }

    // Runs `read` on the node's measure policy without holding a borrow of
    // `state` across the callback or overwriting a replacement policy.
    pub(super) fn with_measure_policy<R>(
        state: &RefCell<Self>,
        read: impl FnOnce(&dyn MeasurePolicy) -> R,
    ) -> R {
        let policy = state.borrow().measure_policy.clone();
        read(policy.as_dyn())
    }

    // Scans `parent`'s bound child span from `*index` under one thread-local
    // access and one `ChildSpanPool`/`PartsSlab` borrow, skipping unplaced and
    // clean children until hitting a dirty child, stale entry, refusal or end.
    #[inline]
    pub(super) fn next_dirty_layout_child(
        parent: &PartsRef,
        expected_span: Option<ChildSpan>,
        index: &mut usize,
    ) -> NextLayoutChild {
        debug_assert_layout_read_guard();
        if !parent.is_live() || parent.child_span() != expected_span {
            return NextLayoutChild::Stale;
        }
        let Some(span) = expected_span else {
            return NextLayoutChild::End;
        };
        let parent_handle = parent.handle();
        crate::thread_state::with_state(|state| {
            let pool = state.child_spans.borrow();
            let slab = state.parts_slab.borrow();
            let entries = pool.entries(span);
            while *index < entries.len() {
                let pair = entries[*index];
                let Some(child_handle) = decode_entry(pair) else {
                    return NextLayoutChild::Stale;
                };
                let Some(child_slot) = slab.live_slot(child_handle) else {
                    return NextLayoutChild::Stale;
                };
                let record = child_slot.parts.record();
                if record.parent() != Some(parent_handle) {
                    return NextLayoutChild::Stale;
                }
                *index += 1;
                if !record.has_in_parent() || !child_slot.parts.cache().dirt().any() {
                    continue;
                }
                if record.read_intrinsics() {
                    return NextLayoutChild::Refuse;
                }
                let Some(constraints) = child_slot.parts.recorded_measured_constraints() else {
                    return NextLayoutChild::Refuse;
                };
                return NextLayoutChild::Dirty {
                    child_id: record.child_id(),
                    constraints,
                    parent_data: record.parent_data_record(child_handle.index()),
                };
            }
            NextLayoutChild::End
        })
    }

    pub(super) fn bind_node(&mut self, key: PartsIndex, node: &LayoutNode) -> ModifierChainInputs {
        self.coordinator_chain.sync(key, node)
    }

    pub(crate) fn bind_subcompose(
        &mut self,
        key: PartsIndex,
        density: crate::density::Density,
        chain: &crate::modifier::ModifierChainHandle,
    ) -> SubcomposeChainPlan {
        let inputs = self.coordinator_chain.sync_subcompose(key, density, chain);
        if !inputs.uses_chain {
            SubcomposeChainPlan::Bypass {
                offset: inputs.offset,
                moved_coordinators: self.coordinator_chain.take_moved(),
            }
        } else if self.coordinator_chain.is_direct() {
            SubcomposeChainPlan::Direct {
                density: density.density(),
                offset: inputs.offset,
            }
        } else {
            SubcomposeChainPlan::General {
                density: density.density(),
                offset: inputs.offset,
            }
        }
    }

    #[inline]
    pub(crate) fn measure_policy(&self) -> &dyn MeasurePolicy {
        self.measure_policy.as_dyn()
    }

    // Gives the node `policy`; returns `(replaced, previous)` so the caller
    // drops any custom policy outside slab borrows.
    pub(crate) fn replace_measure_policy(
        &mut self,
        policy: StoredMeasurePolicy,
    ) -> (bool, StoredMeasurePolicy) {
        let replaced = !self.measure_policy.same_as(&policy);
        let previous = std::mem::replace(&mut self.measure_policy, policy);
        (replaced, previous)
    }

    // Notes that a measure placed the node's coordinators, and says whether
    // one of them moved since the scene last heard of the node. A node
    // without layout modifiers moves only with its size, which the node
    // reports itself.
    pub(super) fn take_moved_coordinators(&self) -> bool {
        self.coordinator_chain.take_moved()
    }

    pub(crate) fn placed_coordinator_rect(
        &self,
        key: PartsIndex,
        ordinal: usize,
        node_size: Size,
        content_offset: crate::modifier::Point,
    ) -> Option<GeometryRect> {
        self.coordinator_chain
            .placed_rect(key, ordinal, node_size, content_offset)
    }
}

#[derive(Default)]
pub(super) struct ChildErrorSlot(std::cell::Cell<Option<Box<cranpose_core::NodeError>>>);

impl ChildErrorSlot {
    pub(super) fn record(&self, err: cranpose_core::NodeError) {
        let first = self.0.take();
        self.0.set(first.or_else(|| Some(Box::new(err))));
    }

    pub(super) fn take(&self) -> Option<cranpose_core::NodeError> {
        self.0.take().map(|err| *err)
    }

    // Starts a measure of a node's children: the error of an outer measure
    // waits until this one ends.
    pub(super) fn enter(&self) -> ChildErrorScope<'_> {
        ChildErrorScope {
            slot: self,
            saved_error: self.0.take(),
        }
    }
}

pub(super) struct ChildErrorScope<'a> {
    slot: &'a ChildErrorSlot,
    saved_error: Option<Box<cranpose_core::NodeError>>,
}

impl Drop for ChildErrorScope<'_> {
    fn drop(&mut self) {
        if let Some(saved) = self.saved_error.take() {
            let current = self.slot.0.take();
            self.slot.0.set(Some(saved).or(current));
        }
    }
}
