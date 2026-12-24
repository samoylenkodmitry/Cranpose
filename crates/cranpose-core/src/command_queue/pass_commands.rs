// The commands that a pass queues. The queue comes with the first of them, so
// a pass that changes no node takes none.

use std::rc::Rc;

use super::{ApplyBatchContext, BatchSubtreeMark, CommandQueue};
use crate::{ApplierHost, NodeError};

// How many applied queues a thread keeps for its passes.
const SPARE_QUEUES: usize = 8;

// The most commands a kept queue has room for. A larger one grew in a spike
// such as the first composition, and keeping it would hold its memory.
const SPARE_CAPACITY: usize = 1024;

#[derive(Default)]
pub(crate) struct PassCommands {
    queue: Option<Box<CommandQueue>>,
}

impl PassCommands {
    #[inline]
    pub(crate) fn queue_mut(&mut self) -> &mut CommandQueue {
        self.queue.get_or_insert_with(spare_queue)
    }

    #[inline]
    pub(crate) fn queued(&self) -> Option<&CommandQueue> {
        self.queue.as_deref()
    }

    #[inline]
    pub(crate) fn has_work(&self) -> bool {
        self.queued().is_some_and(CommandQueue::has_work)
    }

    #[inline]
    pub(crate) fn subtree_mark(&self) -> BatchSubtreeMark {
        self.queued().map_or_else(BatchSubtreeMark::start, |queue| {
            queue.disposals.subtree_mark()
        })
    }

    #[inline]
    pub(crate) fn apply_batch(&mut self, ctx: &ApplyBatchContext<'_>) -> Result<(), NodeError> {
        if self.queue.is_none() && !ctx.has_outside_updates() {
            return Ok(());
        }
        self.queue_mut().apply_batch(ctx)
    }

    // Keeps the queue, applied and empty, for the next pass on this thread.
    pub(crate) fn recycle(self) {
        if let Some(queue) = self.queued()
            && !queue.has_work()
            && queue.within_spare_capacity(SPARE_CAPACITY)
        {
            crate::thread_state::try_runtimes(|state| {
                let mut spare = state.spare_commands.borrow_mut();
                if spare.len() < SPARE_QUEUES {
                    spare.push(self);
                }
            });
        }
    }

    // Lets go of the commands that no pass applied. Their disposals happen on
    // `applier`, or on the one they are bound to.
    pub(crate) fn release(mut self, applier: Option<&Rc<dyn ApplierHost>>) {
        let Some(queue) = &mut self.queue else {
            return;
        };
        if !queue.disposals.has_work() {
            self.recycle();
            return;
        }
        if let Some(applier) = applier {
            queue.disposals.bind_applier(applier);
        }
        std::mem::take(&mut queue.disposals).dispose_on_drop();
    }
}

#[cold]
fn spare_queue() -> Box<CommandQueue> {
    crate::thread_state::try_runtimes(|state| state.spare_commands.borrow_mut().pop())
        .flatten()
        .and_then(|spare| spare.queue)
        .unwrap_or_default()
}
