//! What a layout node keeps between its measures: its children's records,
//! its modifier coordinators and its measure policy.

use std::{
    cell::{Ref, RefCell},
    ops::Deref,
    rc::Rc,
};

use cranpose_ui_layout::{Constraints, MeasurePolicy, ParentData};

use super::{
    ModifierChainInputs, SubcomposeChainPlan, apparent_size::AnsweredSizes,
    coordinator_chain::CoordinatorChain, layout_child_measure_state::LayoutChildren,
};
use crate::{
    modifier::{Rect as GeometryRect, SharedParentData, Size},
    widgets::{
        held_policy::StoredMeasurePolicy,
        nodes::{LayoutNode, LayoutParts},
    },
};

#[derive(Clone, Copy)]
pub(super) struct ParentDataRecord {
    pub(super) bound_frame: bool,
    pub(super) bound_key: Option<usize>,
}

struct PolicyLoan<'a> {
    state: &'a RefCell<LayoutRuntimeState>,
    policy: StoredMeasurePolicy,
}

impl Drop for PolicyLoan<'_> {
    fn drop(&mut self) {
        let replaced = {
            let mut state = self.state.borrow_mut();
            std::mem::replace(
                &mut state.measure_policy,
                std::mem::replace(&mut self.policy, StoredMeasurePolicy::empty()),
            )
        };
        drop(replaced);
    }
}

struct ParentDataLoan {
    key: usize,
    bound: Option<SharedParentData>,
}

impl ParentDataLoan {
    fn new(key: usize, bound: SharedParentData) -> Self {
        Self {
            key,
            bound: Some(bound),
        }
    }

    fn data(&self) -> Option<&ParentData> {
        self.bound.as_ref().and_then(SharedParentData::as_ref)
    }
}

impl Drop for ParentDataLoan {
    fn drop(&mut self) {
        let replaced = self.bound.take().and_then(|bound| {
            crate::thread_state::with(|state| {
                state.child_parent_data.borrow_mut().insert(self.key, bound)
            })
        });
        drop(replaced);
    }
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
        let default_data = ParentData::default();
        LayoutRuntimeState::with_measure_policy(runtime_state, |policy| {
            data.read(|data| policy.reads_parent_data_change(&default_data, data))
        })
    }

    #[cold]
    #[inline(never)]
    fn reads_bound_parent_data_change(
        key: usize,
        runtime_state: &RefCell<LayoutRuntimeState>,
        data: &SharedParentData,
    ) -> bool {
        let taken = crate::thread_state::with(|state| {
            let mut map = state.child_parent_data.borrow_mut();
            if map
                .get(&key)
                .map_or_else(|| !data.is_some(), |bound| bound.same(data))
            {
                return Ok(());
            }
            Err(map.remove(&key))
        });
        let Err(bound) = taken else {
            return false;
        };
        let loan = bound.map(|bound| ParentDataLoan::new(key, bound));
        let default_data = ParentData::default();
        let before = loan
            .as_ref()
            .and_then(ParentDataLoan::data)
            .unwrap_or(&default_data);
        LayoutRuntimeState::with_measure_policy(runtime_state, |policy| {
            data.read(|after| policy.reads_parent_data_change(before, after))
        })
    }
}

pub(super) enum NextLayoutChild {
    End,
    Refuse,
    Dirty {
        child_id: cranpose_core::NodeId,
        constraints: Constraints,
        parent_data: ParentDataRecord,
    },
}

pub(crate) struct LayoutRuntimeState {
    // `None` until the node first binds a child: most nodes are leaves.
    pub(super) children: Option<Rc<LayoutChildren>>,
    pub(super) coordinator_chain: CoordinatorChain,
    pub(super) measure_policy: StoredMeasurePolicy,
}

impl LayoutRuntimeState {
    pub(crate) fn new(measure_policy: StoredMeasurePolicy) -> Self {
        Self {
            children: None,
            coordinator_chain: CoordinatorChain::default(),
            measure_policy,
        }
    }

    // Lets go of what the node held, as it leaves the tree for the recycle
    // pool: its children, its coordinators and its measure policy. The
    // children's list and frame keep their room for the node that comes in.
    pub(crate) fn release_for_recycle(&mut self) {
        self.release_children();
        self.coordinator_chain.clear_rare_inner_size();
        self.coordinator_chain = CoordinatorChain::default();
        self.measure_policy = StoredMeasurePolicy::empty();
    }

    // Makes the state, which `release_for_recycle` let go of, the state of a
    // new node that `policy` measures. Gives `policy` back while a child's
    // record still holds the children's frame.
    pub(crate) fn refill(
        &mut self,
        policy: StoredMeasurePolicy,
    ) -> Result<(), StoredMeasurePolicy> {
        if !self.restart_child_frame() {
            return Err(policy);
        }
        self.measure_policy = policy;
        Ok(())
    }

    // How many weak handles of the node's parts the state holds: a frame with
    // nonzero-z-index children keeps one in `UiThreadState::z_index_parent_parts`.
    pub(crate) fn own_parts_handles(&self) -> usize {
        usize::from(
            self.children
                .as_ref()
                .is_some_and(|children| children.frame.has_z_index_children()),
        )
    }

    pub(super) fn with_measure_policy<R>(
        state: &RefCell<Self>,
        read: impl FnOnce(&dyn MeasurePolicy) -> R,
    ) -> R {
        let policy = std::mem::take(&mut state.borrow_mut().measure_policy);
        let loan = PolicyLoan { state, policy };
        read(loan.policy.as_dyn())
    }

    #[inline]
    pub(super) fn next_dirty_layout_child(&self, index: &mut usize) -> NextLayoutChild {
        let child_states = self.child_states();
        while let Some(state) = child_states.get(*index) {
            *index += 1;
            let record = state.record();
            if !record.has_in_parent() || !state.cache().dirt().any() {
                continue;
            }
            if record.read_intrinsics() {
                return NextLayoutChild::Refuse;
            }
            let Some(constraints) = state.recorded_measured_constraints() else {
                return NextLayoutChild::Refuse;
            };
            return NextLayoutChild::Dirty {
                child_id: record.child_id(),
                constraints,
                parent_data: record.parent_data_record(),
            };
        }
        NextLayoutChild::End
    }

    pub(super) fn bind_node(&mut self, node: &LayoutNode) -> ModifierChainInputs {
        self.coordinator_chain.sync(node)
    }

    pub(crate) fn bind_subcompose(
        &mut self,
        density: crate::density::Density,
        chain: &crate::modifier::ModifierChainHandle,
    ) -> SubcomposeChainPlan {
        let inputs = self.coordinator_chain.sync_subcompose(density, chain);
        if !inputs.uses_chain {
            SubcomposeChainPlan::Bypass {
                density: density.density(),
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

    #[inline]
    pub(super) fn answered_sizes(&self) -> AnsweredSizes {
        self.measure_policy.answered_sizes()
    }

    // Gives the node `policy`; false when it holds that one already.
    pub(crate) fn replace_measure_policy(&mut self, policy: StoredMeasurePolicy) -> bool {
        let replaced = !self.measure_policy.same_as(&policy);
        self.measure_policy = policy;
        replaced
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
        ordinal: usize,
        node_size: Size,
        content_offset: impl Fn() -> crate::modifier::Point,
    ) -> Option<GeometryRect> {
        self.coordinator_chain
            .placed_rect(ordinal, node_size, content_offset)
    }
}

// Borrowed view of a parent's bound child records, holding the single
// shared borrow of `LayoutChildren::list` when the node has children.
pub(super) struct ChildStatesRef<'a>(pub(super) Option<Ref<'a, [Rc<LayoutParts>]>>);

impl Deref for ChildStatesRef<'_> {
    type Target = [Rc<LayoutParts>];

    #[inline]
    fn deref(&self) -> &[Rc<LayoutParts>] {
        self.0.as_deref().unwrap_or(&[])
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

    #[inline]
    pub(super) fn is_set(&self) -> bool {
        let error = self.0.take();
        let is_set = error.is_some();
        if is_set {
            self.0.set(error);
        }
        is_set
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
