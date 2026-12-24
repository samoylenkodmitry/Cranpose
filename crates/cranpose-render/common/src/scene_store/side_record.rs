// The ids of what a few records keep in the store's other arenas. The row
// names its side record by index, and its flags and states tell which of the
// three it holds, so most reads end at the row.

use super::{GraphicsLayerId, PropsId, SceneStore, SideId, TransformId};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SideRecord {
    pub(crate) transform: Option<TransformId>,
    pub(crate) props: Option<PropsId>,
    pub(crate) graphics_layer: Option<GraphicsLayerId>,
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    // The side record of the row at `index`, empty for a row that names none.
    #[inline]
    pub(super) fn side(&self, index: usize) -> SideRecord {
        self.tree[index]
            .side
            .map_or_default(|side| self.sides[side.index()])
    }

    // Changes the side record of the row at `index` with `edit`. One left
    // empty goes.
    pub(super) fn edit_side<R>(
        &mut self,
        index: usize,
        edit: impl FnOnce(&mut SideRecord) -> R,
    ) -> R {
        let row = &mut self.tree[index];
        let mut side = row.side.map_or_default(|held| self.sides[held.index()]);
        let result = edit(&mut side);
        match row.side {
            Some(held) if side == SideRecord::default() => {
                self.sides.remove(held.index());
                row.side = None;
            }
            Some(held) => self.sides[held.index()] = side,
            None if side == SideRecord::default() => {}
            None => row.side = Some(SideId::from_index(self.sides.insert(side))),
        }
        result
    }

    // The transform of the record at `index`, when it keeps one.
    #[inline]
    pub(super) fn transform_id(&self, index: usize) -> Option<TransformId> {
        if !self.tree[index].states.has_transform() {
            return None;
        }
        self.side(index).transform
    }

    // Takes the transform of the record at `index` from it, when it keeps
    // one. The caller removes it from the store's transforms.
    #[inline]
    pub(super) fn take_transform_id(&mut self, index: usize) -> Option<TransformId> {
        if !self.tree[index].states.take_has_transform() {
            return None;
        }
        self.edit_side(index, |side| side.transform.take())
    }

    pub(super) fn give_transform_id(&mut self, index: usize, transform: TransformId) {
        self.tree[index].states.mark_has_transform();
        self.edit_side(index, |side| side.transform = Some(transform));
    }
}
