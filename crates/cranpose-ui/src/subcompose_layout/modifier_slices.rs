use std::rc::Rc;

use super::SubcomposeLayoutNode;
use crate::modifier::{
    ModifierNodeSlices, ModifierSlicesRef, NodeSlices, NodeSlicesGuard, slice_storage,
};

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SubcomposeLayoutNode {
    #[inline]
    fn slices_freshness(&self) -> slice_storage::SlicesFreshness {
        if self.slices_stale.get() {
            slice_storage::SlicesFreshness::Stale
        } else {
            slice_storage::SlicesFreshness::Fresh
        }
    }

    /// Collects the node's modifier slices when its modifier chain changed after the last
    /// collection. A scene calls it, so that reads find current slices.
    pub fn update_modifier_slices(&mut self) {
        let freshness = self.slices_freshness();
        let density = self.inner.borrow().density.density();
        if slice_storage::update_node_slices(
            &mut self.modifier_chain,
            &self.parts,
            slice_storage::DensitySource::Value(density),
            freshness,
        ) {
            self.slices_stale.set(false);
        }
    }

    /// Refreshes stale modifier slices if needed and returns a [`NodeSlices`]
    /// view for scene lowering in a single pass.
    #[inline]
    pub fn refresh_scene_slices(&mut self) -> NodeSlices<'_> {
        let freshness = self.slices_freshness();
        let density = self.inner.borrow().density.density();
        let slices = slice_storage::refresh_node_slices(
            &mut self.modifier_chain,
            &self.parts,
            slice_storage::DensitySource::Value(density),
            freshness,
        );
        if freshness == slice_storage::SlicesFreshness::Stale {
            self.slices_stale.set(false);
        }
        slices
    }

    /// Returns a [`NodeSlicesGuard`] for scene lowering without mutating the
    /// cached slices.
    #[inline]
    pub fn scene_slices(&self) -> NodeSlicesGuard<'_> {
        let density = self.inner.borrow().density.density();
        slice_storage::read_node_slices(
            &self.modifier_chain,
            &self.parts,
            slice_storage::DensitySource::Value(density),
            self.slices_freshness(),
        )
    }

    /// Whether the node's modifier chain changed after its modifier slices were last
    /// collected.
    pub fn modifier_slices_stale(&self) -> bool {
        self.slices_stale.get()
    }

    pub(crate) fn mark_modifier_slices_dirty(&self) {
        self.slices_stale.set(true);
    }

    /// Returns the node's current modifier slices without allocating a shared `Rc`
    /// for simple chains. After its chain changed and before the next scene collects
    /// them, it collects them for this read alone.
    pub fn modifier_slices(&self) -> ModifierSlicesRef {
        slice_storage::borrow_node_slices(
            &self.modifier_chain,
            &self.parts,
            self.inner.borrow().density.density(),
            self.slices_freshness(),
        )
    }

    /// Returns the modifier slices snapshot for rendering.
    pub fn modifier_slices_snapshot(&mut self) -> Rc<ModifierNodeSlices> {
        let density = self.inner.borrow().density.density();
        let freshness = self.slices_freshness();
        slice_storage::snapshot_node_slices(
            &mut self.modifier_chain,
            &self.parts,
            density,
            freshness,
        )
    }
}
