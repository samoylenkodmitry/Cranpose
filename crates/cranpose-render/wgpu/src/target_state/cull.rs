// What a walk of a window leaves out of the scene, by the areas that the target
// last drew its records in.

use cranpose_core::RecordId;
use cranpose_render_common::{
    graph::CONTAINED_DRAW_SLACK,
    scene_store::{Item, OwnedLeaf, SceneStore},
};
use cranpose_ui_graphics::{Point, Rect};

use super::{
    pixel_box::{Edges, NearParts, PixelBox, PixelGrid, PixelRegion, marked},
    shown::Shown,
};

// How a culled walk takes a record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Visit {
    // It leaves the record out: it lies outside the region, as it did.
    Skip,
    // It walks the record, culling beneath it.
    Walk,
    // It walks all the record's subtree: the subtree moved or is new.
    WalkAll,
}

// From how many items on a walk first finds the parts of the region near their
// parent.
const MANY_ITEMS: usize = 16;

// What a window's walk leaves out: the records that did not change and lie
// outside a region, as the target last drew them.
pub(crate) struct Cull<'a> {
    pub(super) region: &'a PixelRegion,
    pub(super) shown: &'a [Shown],
    pub(super) marks: &'a [u32],
    pub(super) stamp: u32,
    pub(super) grid: PixelGrid,
}

// What a walk leaves out of the leaves that one record draws itself.
pub(crate) struct LeafCull<'a> {
    near: NearParts<'a>,
    grid: PixelGrid,
    // Where the space that holds the leaves has its origin in the root's.
    place: Point,
    // No leaf whose bounds lie outside of it, in that space, meets a part.
    around: Edges,
}

impl LeafCull<'_> {
    // Whether what `leaf` draws lies outside the region. Most leaves of a
    // large record lie far from every part, which four comparisons tell.
    #[inline]
    pub(crate) fn leaves_out(&self, leaf: &OwnedLeaf) -> bool {
        leaf.draws_within_bounds()
            && (self.around.leave_out(leaf.origin(), leaf.size()) || self.meets_none(leaf))
    }

    // A record's area on the screen has the same margin.
    #[inline(never)]
    fn meets_none(&self, leaf: &OwnedLeaf) -> bool {
        let (origin, size) = (leaf.origin(), leaf.size());
        let bounds = Rect {
            x: origin.x + self.place.x - CONTAINED_DRAW_SLACK,
            y: origin.y + self.place.y - CONTAINED_DRAW_SLACK,
            width: size.width + CONTAINED_DRAW_SLACK * 2.0,
            height: size.height + CONTAINED_DRAW_SLACK * 2.0,
        };
        PixelBox::of(bounds, self.grid).is_none_or(|pixels| !self.near.meet(pixels))
    }
}

impl Cull<'_> {
    // What to leave out of the `count` leaves that `parent` draws itself, which
    // lie in a space whose origin is at `place` in the root's space.
    #[inline(never)]
    pub(crate) fn leaf_cull(
        &self,
        store: &SceneStore,
        (parent, count): (RecordId, usize),
        place: Point,
    ) -> LeafCull<'_> {
        // A changed record may draw a leaf where it drew nothing before.
        let changed = self
            .marks
            .get(parent.index())
            .is_some_and(|&packed| marked(packed, self.stamp).is_some());
        let near = if changed {
            self.region.all()
        } else {
            self.near(store, parent, count)
        };
        LeafCull {
            around: self
                .grid
                .edges_around(near.union(), CONTAINED_DRAW_SLACK, place),
            near,
            grid: self.grid,
            place,
        }
    }

    // The parts of the region that the `items` items of `parent` may meet.
    #[inline]
    fn near(&self, store: &SceneStore, parent: RecordId, items: usize) -> NearParts<'_> {
        if items >= MANY_ITEMS
            && let Some(parent) = self.shown_at(store, parent)
        {
            self.region.near(parent.pixels())
        } else {
            self.region.all()
        }
    }

    // How a culled walk steps into the record `id`: `None` to skip,
    // `Some(Some(self))` to cull beneath it, `Some(None)` to walk the whole
    // subtree unculled.
    #[inline]
    pub(crate) fn step(&self, store: &SceneStore, id: RecordId) -> Option<Option<&Self>> {
        self.step_near(self.region.all(), store, id)
    }

    // Passes over the records that the walk leaves out from the first of
    // `items` of `parent` on: their count, and how the walk steps into the item
    // after them, `None` past the last one. It reads the target's areas alone,
    // so a record left out costs no read of the record itself. Kept out of line
    // for the registers of its loop.
    #[inline(never)]
    pub(crate) fn pass_over(
        &self,
        store: &SceneStore,
        parent: RecordId,
        items: &[Item],
    ) -> (usize, Option<Option<&Self>>) {
        let region = self.near(store, parent, items.len());
        for (at, item) in items.iter().enumerate() {
            let step = match item.as_child() {
                Some(id) => self.step_near(region, store, id),
                None => Some(Some(self)),
            };
            if step.is_some() {
                return (at, step);
            }
        }
        (items.len(), None)
    }

    // How the target last drew the record `id`.
    #[inline]
    fn shown_at(&self, store: &SceneStore, id: RecordId) -> Option<&Shown> {
        let shown = self.shown.get(id.index())?;
        (shown.generation == store.record_ref(id).generation).then_some(shown)
    }

    #[inline]
    fn step_near(
        &self,
        region: NearParts<'_>,
        store: &SceneStore,
        id: RecordId,
    ) -> Option<Option<&Self>> {
        if let Some(&packed) = self.marks.get(id.index())
            && let Some(visit) = marked(packed, self.stamp)
        {
            return match visit {
                Visit::Skip => None,
                Visit::Walk => Some(Some(self)),
                Visit::WalkAll => Some(None),
            };
        }
        let left_out = self
            .shown_at(store, id)
            .is_some_and(|shown| !region.meet(shown.pixels()));
        (!left_out).then_some(Some(self))
    }
}
