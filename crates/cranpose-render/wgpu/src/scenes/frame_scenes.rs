// The scenes of one frame: its layers, each a part of the bank of its
// nesting depth.

use cranpose_core::collections::growth_slack::GrowthSlack;

use super::{
    SceneView, SceneWriter,
    room_retention::{RoomRetention, room},
    scene_bank::{LayerNode, ListMarks, SceneBank},
};
use crate::{collect::ShownRecord, thread_state};

// A layer of a frame's scenes, by its place among them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayerIndex(u32);

impl LayerIndex {
    // The layer at `index` among a frame's layers.
    pub(super) fn at(index: usize) -> Self {
        Self(u32::try_from(index).expect("a frame holds fewer than 2^32 layers"))
    }

    pub(super) fn index(self) -> usize {
        self.0 as usize
    }
}

// The scenes one collect writes and a frame draws: every layer's draws,
// in one bank of lists for each nesting depth. A frame's scenes go to the
// thread that draws them and come back to be written again, their lists'
// room kept.
pub(crate) struct FrameScenes {
    layers: Vec<LayerNode>,
    // When the room a burst of layers left in their table goes back.
    layer_retention: RoomRetention,
    // The bank of the first depth, which holds the bank of the next; on
    // the heap, as a packet carries the scenes from thread to thread.
    banks: Box<SceneBank>,
    // How the walk of a window's root drew each record it drew in place,
    // while the walk runs.
    shown: Vec<ShownRecord>,
    // Where the layers and every bank stood at the last `save`.
    saved_layers: usize,
    saved_banks: Vec<ListMarks>,
}

// The frame scenes the calling thread built.
pub(crate) fn frame_scenes_built() -> u64 {
    thread_state::with(|state| state.frame_scenes_built.get())
}

impl Default for FrameScenes {
    fn default() -> Self {
        thread_state::with(|state| {
            state
                .frame_scenes_built
                .set(state.frame_scenes_built.get() + 1);
        });
        Self {
            layers: Vec::new(),
            layer_retention: RoomRetention::default(),
            banks: Box::default(),
            shown: Vec::new(),
            saved_layers: 0,
            saved_banks: Vec::new(),
        }
    }
}

impl FrameScenes {
    // Opens a root layer, at the first depth, for a walk to write.
    pub(crate) fn open_root(&mut self) -> SceneWriter<'_> {
        SceneWriter::open(&mut self.banks, (&mut self.layers, &mut self.shown), 0)
    }

    // The draws of `layer`.
    #[inline]
    pub(crate) fn view(&self, layer: LayerIndex) -> SceneView<'_> {
        SceneView::at(&self.layers, layer, (&self.banks, 0))
    }

    // Saves where the scenes stand, for [`Self::restore`] to drop what a
    // walk writes after.
    pub(crate) fn save(&mut self) {
        self.saved_layers = self.layers.len();
        self.saved_banks.clear();
        self.banks
            .for_each_depth(|_, bank| self.saved_banks.push(bank.marks()));
    }

    // Drops the layers written since the last [`Self::save`].
    pub(crate) fn restore(&mut self) {
        self.layers.truncate(self.saved_layers);
        self.banks.for_each_depth(|depth, bank| {
            bank.truncate(&self.saved_banks.get(depth).copied().unwrap_or_default());
        });
    }

    // Drops every layer, keeping the room of the layer table and the banks
    // for the next frame, after each gives back what a burst left past what
    // recent frames take.
    pub(crate) fn clear(&mut self) {
        if self.layer_retention.settle(room(&self.layers)) {
            self.layers.trim_growth_slack();
        }
        self.layers.clear();
        self.banks.for_each_depth(|_, bank| bank.clear());
    }

    // Gives back at rest the room the layer table and the banks keep past
    // what they hold, and the room of the list of records shown, which a
    // walk lends again cleared.
    pub(crate) fn trim(&mut self) {
        self.layers.trim_growth_slack();
        self.shown.clear();
        self.shown.trim_growth_slack();
        self.banks.for_each_depth(|_, bank| bank.trim());
    }

    // Total text draws collected across all layer depths for this frame.
    pub(crate) fn total_texts(&self) -> usize {
        self.banks.total_texts()
    }

    // The bytes of room the layer table, the list of records shown and the
    // banks keep, with the banks themselves.
    pub(crate) fn heap_bytes(&self) -> usize {
        room(&self.layers).1
            + room(&self.shown).1
            + room(&self.saved_banks).1
            + self.banks.heap_bytes()
    }

    // Takes the list a window's walk records how it draws each record
    // into, for the walk that writes these scenes next.
    pub(crate) fn lend_shown(&mut self, shown: &mut Vec<ShownRecord>) {
        shown.clear();
        std::mem::swap(&mut self.shown, shown);
    }

    // Gives back the list [`Self::lend_shown`] lent.
    pub(crate) fn return_shown(&mut self, shown: &mut Vec<ShownRecord>) {
        std::mem::swap(&mut self.shown, shown);
    }
}
