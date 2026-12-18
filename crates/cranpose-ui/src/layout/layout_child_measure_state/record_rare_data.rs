use cranpose_core::NodeId;
use cranpose_ui_layout::{FlexParentData, ParentData};

use super::{
    FLAG_BOUND_FRAME, FLAG_HAS_PARENT_DATA, FLAG_HAS_SUBCOMPOSE_SLOT, LayoutChildMeasureState,
};
use crate::{modifier::SharedParentData, subcompose_layout::SubcomposeSlot};

impl Drop for LayoutChildMeasureState {
    fn drop(&mut self) {
        let has_pd = self.flag(FLAG_HAS_PARENT_DATA);
        let has_slot = self.flag(FLAG_HAS_SUBCOMPOSE_SLOT);
        if (has_pd || has_slot)
            && let Some(child) = self.node_id.get()
        {
            let removed = crate::thread_state::try_with(|state| {
                let mut table = state.child_rare_data.try_borrow_mut().ok()?;
                table.set_subcompose_slot(child, None);
                Some(table.replace_parent_data(child, SharedParentData::default()))
            });
            drop(removed);
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the record's rare data, which the thread keeps by child id, in its file"
)]
impl LayoutChildMeasureState {
    #[inline]
    pub(in crate::layout) fn subcompose_slot(&self) -> Option<SubcomposeSlot> {
        if !self.flag(FLAG_HAS_SUBCOMPOSE_SLOT) {
            return None;
        }
        let child = self.node_id.get()?;
        crate::thread_state::with(|s| s.child_rare_data.borrow().subcompose_slot(child))
    }

    pub(in crate::layout) fn set_subcompose_slot(
        &self,
        child: NodeId,
        slot: Option<SubcomposeSlot>,
    ) {
        if slot.is_none() {
            self.clear_subcompose_slot();
            return;
        }
        self.set_node_id(child);
        crate::thread_state::with(|s| {
            s.child_rare_data
                .borrow_mut()
                .set_subcompose_slot(child, slot)
        });
        self.set_flag(FLAG_HAS_SUBCOMPOSE_SLOT, true);
    }

    pub(super) fn clear_subcompose_slot(&self) {
        if self.flag(FLAG_HAS_SUBCOMPOSE_SLOT) {
            if let Some(child) = self.node_id.get() {
                crate::thread_state::with(|s| {
                    s.child_rare_data
                        .borrow_mut()
                        .set_subcompose_slot(child, None);
                });
            }
            self.set_flag(FLAG_HAS_SUBCOMPOSE_SLOT, false);
        }
    }

    // Makes `child` the node the record is of, and moves the record's rare
    // data with it when the record held it for another id.
    pub(super) fn set_node_id(&self, child: NodeId) {
        let held = self.node_id.get();
        self.node_id.set(Some(child));
        if let Some(previous) = held
            && previous != child
            && self.revision_and_flags.get() & (FLAG_HAS_PARENT_DATA | FLAG_HAS_SUBCOMPOSE_SLOT)
                != 0
        {
            crate::thread_state::with(|s| {
                s.child_rare_data.borrow_mut().move_child(previous, child)
            });
        }
    }

    #[inline]
    pub(in crate::layout) fn flex_parent_data(&self) -> Option<FlexParentData> {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return None;
        }
        let child = self.node_id.get()?;
        crate::thread_state::with(|state| {
            let table = state.child_rare_data.borrow();
            let data = table.parent_data(child)?.as_ref()?;
            data.has_weight()
                .then(|| FlexParentData::new(data.weight, data.fill))
        })
    }

    #[inline]
    pub(in crate::layout) fn parent_data(&self) -> ParentData {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return ParentData::default();
        }
        let Some(child) = self.node_id.get() else {
            return ParentData::default();
        };
        crate::thread_state::with(|state| {
            state
                .child_rare_data
                .borrow()
                .parent_data(child)
                .and_then(SharedParentData::as_ref)
                .cloned()
                .unwrap_or_default()
        })
    }

    #[inline]
    pub(in crate::layout) fn is_window_popup_layer(&self) -> bool {
        if !self.flag(FLAG_HAS_PARENT_DATA) {
            return false;
        }
        let Some(child) = self.node_id.get() else {
            return false;
        };
        crate::thread_state::with(|state| {
            state
                .child_rare_data
                .borrow()
                .parent_data(child)
                .and_then(SharedParentData::as_ref)
                .and_then(|data| data.layout_data.as_deref())
                .is_some_and(|layout_data| {
                    let layout_data: &dyn std::any::Any = layout_data;
                    layout_data.is::<crate::modifier::WindowPopupLayer>()
                })
        })
    }

    // Whether `policy` reads a change from the parent data of the record's
    // last bind to `data`. A record no parent holds reads it as changed.
    #[inline]
    pub(in crate::layout) fn parent_data_record(
        &self,
    ) -> crate::layout::layout_runtime_state::ParentDataRecord {
        crate::layout::layout_runtime_state::ParentDataRecord {
            bound_frame: self.flag(FLAG_BOUND_FRAME),
            bound_key: self
                .node_id
                .get()
                .filter(|_| self.flag(FLAG_HAS_PARENT_DATA)),
        }
    }

    pub(super) fn set_parent_data(&self, data: &SharedParentData) {
        if data.is_some()
            && let Some(child) = self.node_id.get()
        {
            let replaced = crate::thread_state::with(|s| {
                s.child_rare_data
                    .borrow_mut()
                    .replace_parent_data(child, data.clone())
            });
            drop(replaced);
            self.set_flag(FLAG_HAS_PARENT_DATA, true);
        } else {
            self.clear_parent_data();
        }
    }

    pub(super) fn clear_parent_data(&self) {
        if self.flag(FLAG_HAS_PARENT_DATA) {
            if let Some(child) = self.node_id.get() {
                let removed = crate::thread_state::with(|s| {
                    s.child_rare_data
                        .borrow_mut()
                        .replace_parent_data(child, SharedParentData::default())
                });
                drop(removed);
            }
            self.set_flag(FLAG_HAS_PARENT_DATA, false);
        }
    }
}
