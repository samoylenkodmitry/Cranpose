// What an update made, changed or moved, as the list of stamps a reader works
// through in place of a walk over the store. A record comes once in an
// update, and an owned leaf that changed alone names itself in place of its
// parent.

use std::num::NonZeroU32;

use cranpose_core::{RecordId, RecordRef};

use super::{SceneStore, SceneVersion};

/// The place of an owned leaf in [`LayerRef::owned_leaves`] of its parent.
///
/// [`LayerRef::owned_leaves`]: super::LayerRef::owned_leaves
// Holds one past the place, so a stamp takes no word more for its kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LeafSlot(NonZeroU32);

impl LeafSlot {
    fn of(index: usize) -> Option<Self> {
        let past = u32::try_from(index).ok()?.checked_add(1)?;
        NonZeroU32::new(past).map(Self)
    }

    /// The index of the leaf among its parent's owned leaves.
    pub fn index(self) -> usize {
        self.0.get() as usize - 1
    }
}

/// What an update made, changed or moved, without how.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneStamp {
    /// The record itself. An owned leaf made or removed counts as a change
    /// of its parent.
    Record(RecordRef),
    /// An owned leaf that the update wrote again in its place, while it
    /// changed nothing else of the parent before.
    Leaf {
        /// The record that owns the leaf.
        parent: RecordRef,
        /// The leaf, in the parent as the update left it.
        leaf: LeafSlot,
    },
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SceneStore {
    /// Whether `id` changed itself or moved in the latest `updates` updates.
    /// An owned leaf that changed alone does not count.
    #[inline]
    pub fn changed_within(&self, id: RecordId, updates: u32) -> bool {
        let row = &self.tree[id.index()];
        let now = self.update();
        !row.states.leaf_stamped()
            && (now.since(row.content_rev) < updates || now.since(row.place_rev) < updates)
    }

    // Whether the store follows stamps and the update in progress did not
    // stamp the record at `index` itself.
    #[inline]
    fn lacks_stamp(&self, index: usize) -> bool {
        let tree = &self.tree[index];
        self.journal.follows_stamps()
            && (tree.states.leaf_stamped()
                || (tree.content_rev != self.update() && tree.place_rev != self.update()))
    }

    // Lists the record at `index` among those the update changed, unless a
    // stamp of the update shows it listed.
    #[inline]
    pub(super) fn touch(&mut self, index: usize) {
        if self.lacks_stamp(index) {
            self.stamp_record(index);
        }
    }

    #[cold]
    #[inline(never)]
    fn stamp_record(&mut self, index: usize) {
        self.tree[index].states.forget_leaf_stamped();
        self.journal.stamp(SceneStamp::Record(RecordRef {
            id: RecordId::from_index(index).expect("a row is a record"),
            generation: self.generations[index],
        }));
    }

    // Notes that the update in progress wrote the owned leaf `slot` of
    // `parent` again in its place: a content change of `parent`, whose stamp
    // names the leaf alone while nothing else of `parent` changed.
    pub(crate) fn note_leaf_change(&mut self, parent: RecordId, slot: usize) {
        let index = parent.index();
        if self.lacks_stamp(index) {
            match LeafSlot::of(slot).filter(|_| self.journal.names_leaves()) {
                Some(leaf) => {
                    self.tree[index].states.mark_leaf_stamped();
                    let parent = self.record_ref(parent);
                    self.journal.stamp(SceneStamp::Leaf { parent, leaf });
                }
                None => self.stamp_record(index),
            }
        }
        self.change_content(parent);
    }

    /// What the updates after `read` made, changed or moved, while the store
    /// follows [`RecordEvents::STAMPS`]; a record may come more than once.
    /// `None` for no version, a version of another store or one older than
    /// the store keeps, or when an update made more stamps than the store
    /// keeps.
    pub fn stamps_since(&self, read: Option<SceneVersion>) -> Option<&[SceneStamp]> {
        let read = read.filter(|read| read.store == self.id())?;
        self.journal.stamps_since(read.update(), self.update())
    }
}
