//! A borrow of the node tree for a walk that also runs closures of the app.

use std::ops::{Deref, DerefMut};

use cranpose_core::{ApplierGuard, ApplierHandle, MemoryApplier, NodeId};
use cranpose_foundation::{SemanticsConfiguration, SemanticsReach, SemanticsSources};

use super::live_layout_node::live_layout_node;

pub(crate) struct BorrowedTree<'a> {
    handle: &'a ApplierHandle<MemoryApplier>,
    // `None` while `released` runs.
    applier: Option<ApplierGuard<'a, MemoryApplier>>,
}

impl<'a> BorrowedTree<'a> {
    pub(crate) fn of(handle: &'a ApplierHandle<MemoryApplier>) -> Self {
        Self {
            handle,
            applier: Some(handle.borrow()),
        }
    }

    // Ends the borrow, runs `run` and borrows the tree again. A closure of
    // the app runs in here alone: it may hold the handle of the tree too.
    fn released<R>(&mut self, run: impl FnOnce() -> R) -> R {
        self.applier = None;
        let result = run();
        self.applier = Some(self.handle.borrow());
        result
    }

    // Asks `sources` what they report, into the configuration that `scratch`
    // holds between the nodes of a walk. Answers whether they report anything.
    pub(super) fn report_into(
        &mut self,
        sources: &SemanticsSources,
        scratch: &mut Option<SemanticsConfiguration>,
    ) -> bool {
        if sources.is_empty() {
            return false;
        }
        let config = scratch.get_or_insert_default();
        config.reset();
        self.released(|| sources.merge_into(config))
    }

    pub(super) fn report(&mut self, sources: &SemanticsSources) -> Option<SemanticsConfiguration> {
        if sources.is_empty() {
            return None;
        }
        self.released(|| sources.configuration())
    }

    // Asks `sources`, the ones of `node_id`, for its reach, and keeps it with
    // the node.
    pub(super) fn ask_reach(
        &mut self,
        node_id: NodeId,
        sources: &SemanticsSources,
    ) -> SemanticsReach {
        if sources.is_empty() {
            return SemanticsReach::default();
        }
        let reach = self.released(|| sources.reach());
        if let Some(node) = live_layout_node(self, node_id) {
            node.keep_reach(reach);
        }
        reach
    }

    /// The reach of the layout or subcompose node that holds `node_id`, or
    /// `None` where the tree holds no such node.
    pub(crate) fn reach_of(&mut self, node_id: NodeId) -> Option<SemanticsReach> {
        let node = live_layout_node(self, node_id).filter(|node| node.id() == Some(node_id))?;
        if let Some(known) = node.known_reach() {
            return Some(known);
        }
        let sources = node.semantics_sources();
        Some(self.ask_reach(node_id, &sources))
    }
}

impl Deref for BorrowedTree<'_> {
    type Target = MemoryApplier;

    fn deref(&self) -> &Self::Target {
        self.applier.as_deref().expect("no closure of the app runs")
    }
}

impl DerefMut for BorrowedTree<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.applier
            .as_deref_mut()
            .expect("no closure of the app runs")
    }
}
