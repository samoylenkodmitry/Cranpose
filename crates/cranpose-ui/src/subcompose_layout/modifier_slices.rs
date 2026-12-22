use std::rc::Rc;

use super::SubcomposeLayoutNode;
use crate::modifier::ModifierNodeSlices;

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl SubcomposeLayoutNode {
    /// Collects the node's modifier slices when its modifier chain changed after the last
    /// collection. A scene calls it, so that reads find current slices.
    pub fn update_modifier_slices(&mut self) {
        self.modifier_slices_snapshot
            .update(|| crate::modifier::SlicesSource {
                chain: self.modifier_chain.chain(),
                parts: self.parts.handle(),
                density: self.inner.borrow().density.density(),
            });
    }

    /// Whether the node's modifier chain changed after its modifier slices were last
    /// collected.
    pub fn modifier_slices_stale(&self) -> bool {
        self.modifier_slices_snapshot.is_stale()
    }

    pub(crate) fn mark_modifier_slices_dirty(&self) {
        self.modifier_slices_snapshot.mark_stale();
    }

    fn slices_source(&self) -> crate::modifier::SlicesSource<'_> {
        crate::modifier::SlicesSource {
            chain: self.modifier_chain.chain(),
            parts: self.parts.handle(),
            density: self.inner.borrow().density.density(),
        }
    }

    /// Borrows the node's current modifier slices without allocating a shared `Rc`. After its
    /// chain changed and before the next scene collects them, it collects them for
    /// this read alone.
    pub fn modifier_slices(&self) -> crate::modifier::ModifierSlicesRef<'_> {
        if self.modifier_slices_snapshot.is_stale() {
            return crate::modifier::ModifierSlicesRef::aside(&self.slices_source());
        }
        self.modifier_slices_snapshot.borrow()
    }

    /// Returns the modifier slices snapshot for rendering.
    pub fn modifier_slices_snapshot(&mut self) -> Rc<ModifierNodeSlices> {
        if self.modifier_slices_snapshot.is_stale() {
            return crate::modifier::collect_slices_aside(&self.slices_source());
        }
        self.modifier_slices_snapshot.get()
    }
}
