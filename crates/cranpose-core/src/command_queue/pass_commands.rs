// The commands that a pass queues. The queue comes with the first of them, so
// a pass that changes no node takes none.

use std::{cell::RefCell, rc::Rc};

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

    // Takes the commands that the nodes queued while the ones of this queue
    // ran. An apply leaves only disposals behind, which stay ahead.
    #[cold]
    #[inline(never)]
    fn append_queued_during_apply(&mut self, mut during: Self) {
        if during.has_work() {
            std::mem::swap(self, &mut during);
            let queued = self.queue_mut();
            let mut disposals = std::mem::take(&mut during.queue_mut().disposals);
            disposals.append_parked(std::mem::take(&mut queued.disposals));
            queued.disposals = disposals;
        }
        during.recycle();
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

// The queue of a pass while its commands run. The pass takes it back at the
// end, also from a command that panicked.
pub(crate) struct ApplyingCommands<'a> {
    pass: &'a RefCell<PassCommands>,
    pub(crate) commands: PassCommands,
}

impl<'a> ApplyingCommands<'a> {
    #[inline]
    pub(crate) fn of(pass: &'a RefCell<PassCommands>) -> Self {
        Self {
            pass,
            commands: pass.take(),
        }
    }
}

impl Drop for ApplyingCommands<'_> {
    #[inline]
    fn drop(&mut self) {
        let mut pass = self.pass.borrow_mut();
        std::mem::swap(&mut *pass, &mut self.commands);
        if self.commands.queue.is_some() {
            pass.append_queued_during_apply(std::mem::take(&mut self.commands));
        }
    }
}

#[cold]
fn spare_queue() -> Box<CommandQueue> {
    crate::thread_state::try_runtimes(|state| state.spare_commands.borrow_mut().pop())
        .flatten()
        .and_then(|spare| spare.queue)
        .unwrap_or_default()
}
