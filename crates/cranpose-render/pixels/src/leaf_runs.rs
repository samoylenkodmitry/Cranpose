//! Where a scene holds the items of a layer's owned leaves, noted for each
//! layer of which a leaf changed alone. The next such leaf then pushes its
//! items over the old ones and nothing of the layer beside it. The notes of a
//! layer end with its record and with a splice beneath it, which moves the
//! items that follow.

use std::{num::NonZeroU32, ops::Range};

use cranpose_render_common::scene_store::LeafSlot;

use crate::scene::RasterScene;

// The items of one owned leaf, counted from the first item of its layer.
#[derive(Clone, Copy)]
pub(crate) struct LeafRun {
    start: u32,
    end: u32,
}

// Where the notes of a layer begin in the scene's list, held as one past the
// place: the runs of its leaves follow each other in the leaves' order.
#[derive(Clone, Copy)]
pub(crate) struct FirstRun(NonZeroU32);

impl FirstRun {
    fn at(place: usize) -> Option<Self> {
        let past = u32::try_from(place).ok()?.checked_add(1)?;
        NonZeroU32::new(past).map(Self)
    }

    fn place(self) -> usize {
        self.0.get() as usize - 1
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the notes on owned leaves are one concern of the scene"
)]
impl RasterScene {
    // Starts the notes on the leaves of the layer whose record at `record`
    // pushes now, `leaves` of them.
    #[cold]
    #[inline(never)]
    pub(crate) fn start_leaf_runs(&mut self, record: usize, leaves: usize) {
        // The notes of layers that pushed again since stay in the list until
        // it holds more than the scene and the layer can use.
        let most = 2 * self.order.len().max(leaves);
        if self.leaf_runs.len() + leaves > most {
            self.leaf_runs.clear();
            for subtree in &mut self.subtrees {
                subtree.leaves = None;
            }
        }
        self.subtrees[record].leaves = FirstRun::at(self.leaf_runs.len());
    }

    // Notes that the leaf after the one noted last, of the layer whose record
    // is at `record`, pushed its items from `start` of the draw order on.
    #[cold]
    #[inline(never)]
    pub(crate) fn note_leaf_run(&mut self, record: usize, start: usize) {
        let first = self.subtrees[record].start.order;
        let from_first = |order: usize| u32::try_from(order - first).unwrap_or(u32::MAX);
        let run = LeafRun {
            start: from_first(start),
            end: from_first(self.counts().order),
        };
        self.leaf_runs.push(run);
    }

    // Where the draw order holds the items of the owned leaf at `leaf` of
    // the layer whose record is at `record`, when the scene has notes on it.
    fn leaf_items(&self, record: usize, leaf: LeafSlot) -> Option<Range<usize>> {
        let layer = &self.subtrees[record];
        let run = self.leaf_runs.get(layer.leaves?.place() + leaf.index())?;
        let first = layer.start.order;
        let items = first + run.start as usize..first + run.end as usize;
        (items.start <= items.end && items.end <= layer.stop.order).then_some(items)
    }

    // The leaf at `leaf` of the layer whose record is at `record` pushes next,
    // over its old items. `false` when the scene has no notes on it.
    pub(crate) fn rewrite_leaf(&mut self, record: usize, leaf: LeafSlot) -> bool {
        let Some(items) = self.leaf_items(record, leaf) else {
            return false;
        };
        let Some(rewrite) = self.rewrite.as_deref_mut() else {
            return false;
        };
        rewrite.start_leaf(&self.order, items);
        true
    }

    // The leaf that `rewrite_leaf` started pushed all its items.
    pub(crate) fn end_leaf(&mut self) {
        if let Some(rewrite) = self.rewrite.as_deref_mut() {
            rewrite.end_leaf();
        }
    }
}
