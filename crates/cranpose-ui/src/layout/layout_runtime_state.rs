//! What a layout node keeps between its measures: its children's records,
//! its modifier coordinators and its measure policy.

use std::{any::Any, cell::Ref, ops::Deref, rc::Rc};

use cranpose_ui_layout::{Measurable, Measurables, MeasurePolicy};

use super::{
    ModifierChainInputs, SubcomposeChainPlan, coordinator_chain::CoordinatorChain,
    layout_child_measurable::LayoutChildMeasurable, layout_child_measure_state::LayoutChildren,
};
use crate::{
    modifier::{Rect as GeometryRect, Size, WindowPopupLayer},
    widgets::{held_policy::StoredMeasurePolicy, nodes::LayoutNode},
};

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
        content_offset: crate::modifier::Point,
    ) -> Option<GeometryRect> {
        self.coordinator_chain
            .placed_rect(ordinal, node_size, content_offset)
    }
}

// Borrowed view of a parent's bound child records, holding the single
// shared borrow of `LayoutChildren::list` when the node has children.
pub(super) struct ChildStatesRef<'a>(pub(super) Option<Ref<'a, [LayoutChildMeasurable]>>);

impl Deref for ChildStatesRef<'_> {
    type Target = [LayoutChildMeasurable];

    #[inline]
    fn deref(&self) -> &[LayoutChildMeasurable] {
        self.0.as_deref().unwrap_or(&[])
    }
}

// Adapter exposing a borrowed slice of bound children as a `MeasurableList`.
pub(super) struct ChildMeasurableList<'a>(&'a [LayoutChildMeasurable]);

impl cranpose_ui_layout::MeasurableList for ChildMeasurableList<'_> {
    fn len(&self) -> usize {
        self.0.len()
    }

    fn get(&self, index: usize) -> Option<&dyn Measurable> {
        self.0.get(index).map(|child| child as &dyn Measurable)
    }
}

impl<'a> ChildMeasurableList<'a> {
    pub(super) fn new(children: &'a [LayoutChildMeasurable]) -> Self {
        Self(children)
    }

    // The children the node's measure policy measures: all of them but a
    // window root's popup layer.
    pub(super) fn measurables(&'a self, chain: &ModifierChainInputs) -> Measurables<'a> {
        if self.0.is_empty() {
            return Measurables::empty();
        }
        let children = Measurables::new(self);
        if chain.window_root && popup_layer_in(self.0).is_some() {
            children.take(children.len() - 1)
        } else {
            children
        }
    }
}

// A window root's popup layer: its last child, when that child is one.
// The child's data is read through `Any`, whose methods run no code of
// the app: callers look for the layer under the runtime state's borrow.
pub(super) fn popup_layer_in(children: &[LayoutChildMeasurable]) -> Option<&LayoutChildMeasurable> {
    let last = children.last()?;
    let record = last.record();
    let is_layer = record.has_parent_data()
        && record.with_parent_data(|data| {
            data.layout_data.as_deref().is_some_and(|layout_data| {
                let layout_data: &dyn Any = layout_data;
                layout_data.is::<WindowPopupLayer>()
            })
        });
    is_layer.then_some(last)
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

    pub(super) fn enter<'a>(
        &'a self,
        state: &'a std::cell::RefCell<LayoutRuntimeState>,
    ) -> LayoutRuntimeFrameBindingCleanup<'a> {
        LayoutRuntimeFrameBindingCleanup {
            slot: self,
            state,
            saved_error: self.0.take(),
        }
    }
}

pub(super) struct LayoutRuntimeFrameBindingCleanup<'a> {
    slot: &'a ChildErrorSlot,
    state: &'a std::cell::RefCell<LayoutRuntimeState>,
    saved_error: Option<Box<cranpose_core::NodeError>>,
}

impl Drop for LayoutRuntimeFrameBindingCleanup<'_> {
    fn drop(&mut self) {
        self.state.borrow().unbind_children();
        if let Some(saved) = self.saved_error.take() {
            let current = self.slot.0.take();
            self.slot.0.set(Some(saved).or(current));
        }
    }
}
