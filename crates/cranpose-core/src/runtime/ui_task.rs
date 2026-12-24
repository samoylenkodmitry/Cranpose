#![expect(
    clippy::multiple_inherent_impl,
    reason = "the runtime's task entry points live with the task they queue"
)]

use std::rc::Rc;

use super::{Runtime, RuntimeHandle, RuntimeInner};

// Work queued for the runtime thread: a closure that runs once, or a task
// its owner keeps and queues again without allocating.
pub(super) enum UiTask {
    Once(Box<dyn FnOnce() + 'static>),
    Shared(Rc<dyn Fn() + 'static>),
}

impl UiTask {
    pub(super) fn run(self) {
        match self {
            Self::Once(task) => task(),
            Self::Shared(task) => task(),
        }
    }
}

impl RuntimeInner {
    #[inline(never)]
    fn run_waiting_tasks(&self) {
        let waiting = self.local_tasks.borrow().len();
        for _ in 0..waiting {
            // A task that drains the queue itself leaves fewer.
            let Some(task) = self.local_tasks.borrow_mut().pop_front() else {
                break;
            };
            task.run();
        }
        self.clear_needs_frame_if_idle();
    }
}

impl Runtime {
    /// Runs the UI tasks that wait now, each once. A task that one of them
    /// queues waits for the next [`RuntimeHandle::drain_ui`].
    ///
    /// A frame calls this between its layout and its drawing: a draw that
    /// reads a state the layout wrote hears of the write before it draws.
    #[inline]
    pub fn run_waiting_ui_tasks(&self) {
        if !self.inner.local_tasks.borrow().is_empty() {
            self.inner.run_waiting_tasks();
        }
    }
}

impl RuntimeHandle {
    /// Schedules work that must run on the runtime thread.
    ///
    /// The closure executes on the UI thread immediately when the runtime
    /// drains its local queue, so it may capture `Rc`/`RefCell` values. Calling
    /// this from any other thread is a logic error and will panic in debug
    /// builds via the inner assertion.
    pub fn enqueue_ui_task(&self, task: Box<dyn FnOnce() + 'static>) {
        if let Some(inner) = self.inner.upgrade() {
            inner.enqueue_ui_task(UiTask::Once(task));
        } else {
            task();
        }
    }

    /// Schedules `task`, which its owner keeps and schedules again, to run on
    /// the runtime thread, as [`RuntimeHandle::enqueue_ui_task`] runs a
    /// closure once. Scheduling it clones the `Rc` and allocates nothing.
    pub fn enqueue_shared_ui_task(&self, task: Rc<dyn Fn() + 'static>) {
        match self.inner.upgrade() {
            Some(inner) => inner.enqueue_ui_task(UiTask::Shared(task)),
            None => task(),
        }
    }
}
