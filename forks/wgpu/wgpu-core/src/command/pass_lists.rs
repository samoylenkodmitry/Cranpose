use alloc::vec::Vec;

use super::{ArcRenderCommand, DynamicOffsets};
use crate::lock::{rank, Mutex};

/// The most lists kept: the passes of one frame wait for the encoder's
/// `finish` together, each with a list of its own.
const KEPT_LISTS: usize = 16;
/// A list with room for more commands than this goes once a pass fills less
/// than a quarter of it.
const ALWAYS_KEPT_COMMANDS: usize = 1024;

/// The commands of a render pass and the dynamic offsets that they consume.
#[derive(Default)]
pub(super) struct PassList {
    pub(super) commands: Vec<ArcRenderCommand>,
    pub(super) dynamic_offsets: DynamicOffsets,
}

/// The emptied lists of encoded render passes, owned by a `Device`: the next
/// pass records into their room instead of growing a list from nothing.
pub(crate) struct PassLists {
    free: Mutex<Vec<PassList>>,
}

impl PassLists {
    pub(crate) fn new() -> Self {
        Self {
            free: Mutex::new(rank::PASS_LISTS_FREE, Vec::new()),
        }
    }

    pub(super) fn take(&self) -> PassList {
        self.free.lock().pop().unwrap_or_default()
    }

    /// Keeps the room of `list`, which held `used` commands.
    pub(super) fn give_back(&self, mut list: PassList, used: usize) {
        let room = list.commands.capacity();
        if room == 0 || (room > ALWAYS_KEPT_COMMANDS && used < room / 4) {
            return;
        }
        list.commands.clear();
        list.dynamic_offsets.clear();
        let mut free = self.free.lock();
        if free.len() < KEPT_LISTS {
            free.push(list);
        }
    }
}
