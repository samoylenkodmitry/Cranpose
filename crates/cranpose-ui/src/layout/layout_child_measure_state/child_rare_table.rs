use cranpose_core::{
    NodeId,
    collections::id_pages::{IdPages, Vacant},
};

use crate::{modifier::SharedParentData, subcompose_layout::SubcomposeSlot};

// What a parent's record of a child holds for few children.
#[derive(Default)]
struct ChildRareData {
    parent_data: SharedParentData,
    subcompose_slot: Option<SubcomposeSlot>,
}

impl Vacant for ChildRareData {
    fn vacant() -> Self {
        Self::default()
    }

    fn is_vacant(&self) -> bool {
        !self.parent_data.is_some() && self.subcompose_slot.is_none()
    }
}

// The rare data of the thread's child records, by the child's id: a read
// indexes two arrays, so its cost depends on no address and no hash.
pub(crate) struct ChildRareTable(IdPages<ChildRareData, 256, 32>);

impl ChildRareTable {
    pub(crate) const fn new() -> Self {
        Self(IdPages::new())
    }

    #[inline]
    pub(crate) fn parent_data(&self, child: NodeId) -> Option<&SharedParentData> {
        self.0
            .entry(child.0)
            .map(|data| &data.parent_data)
            .filter(|data| data.is_some())
    }

    #[inline]
    pub(crate) fn subcompose_slot(&self, child: NodeId) -> Option<SubcomposeSlot> {
        self.0.entry(child.0).and_then(|data| data.subcompose_slot)
    }

    // Makes `data` the parent data of `child`, returning what it held.
    pub(crate) fn replace_parent_data(
        &mut self,
        child: NodeId,
        data: SharedParentData,
    ) -> SharedParentData {
        if !data.is_some() && self.0.entry(child.0).is_none() {
            return data;
        }
        let mut held = data;
        self.0.update(child.0, |entry| {
            std::mem::swap(&mut entry.parent_data, &mut held)
        });
        held
    }

    pub(crate) fn set_subcompose_slot(&mut self, child: NodeId, slot: Option<SubcomposeSlot>) {
        if slot.is_none() && self.0.entry(child.0).is_none() {
            return;
        }
        self.0.update(child.0, |entry| entry.subcompose_slot = slot);
    }

    // Moves what `from` held to `to`, as a record's child takes another id.
    pub(crate) fn move_child(&mut self, from: NodeId, to: NodeId) {
        let mut moved = ChildRareData::default();
        if self.0.entry(from.0).is_none() {
            return;
        }
        self.0
            .update(from.0, |entry| std::mem::swap(entry, &mut moved));
        if !moved.is_vacant() {
            self.0.insert_held(to.0, moved);
        }
    }
}
