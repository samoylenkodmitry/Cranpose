// The queue of the pipelines that frames asked for, in the order of the need.

use std::collections::VecDeque;

use super::Job;

// A frame shows nothing for a draw whose pipeline is missing, so its job runs
// ahead of the ones whose draws a stand-in covers. Each kind keeps its order.
#[derive(Default)]
pub(super) struct DemandQueue {
    missing: VecDeque<Job>,
    covered: VecDeque<Job>,
}

impl DemandQueue {
    pub(super) fn push_missing(&mut self, job: Job) {
        self.missing.push_back(job);
    }

    #[cfg(target_arch = "wasm32")]
    pub(super) fn push_stand_in(&mut self, job: Job) {
        self.missing.push_front(job);
    }

    pub(super) fn push_covered(&mut self, job: Job) {
        self.covered.push_back(job);
    }

    pub(super) fn pop_front(&mut self) -> Option<Job> {
        self.missing
            .pop_front()
            .or_else(|| self.covered.pop_front())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.covered.is_empty()
    }

    #[cfg(all(target_arch = "wasm32", feature = "gl-templates"))]
    pub(super) fn misses(&self) -> bool {
        !self.missing.is_empty()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn len(&self) -> usize {
        self.missing.len() + self.covered.len()
    }
}
