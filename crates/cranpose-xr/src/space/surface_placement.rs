//! Live surface placement and subspace origin queries on a space.

use super::{PanelKind, Ride, Space};
use crate::{Pose, surface_placement::SurfaceUpdate};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "live surface placement in its own file"
)]
impl Space {
    // Moves, resizes or crops a surface panel directly in the frame loop without recomposing.
    pub(crate) fn update_surface(&self, id: u64, update: SurfaceUpdate) {
        let mut entries = self.inner.entries.borrow_mut();
        if let Some(entry) = entries
            .iter_mut()
            .find(|e| e.slot.id == id && matches!(e.slot.kind, PanelKind::Surface(..)))
        {
            entry.placed.merge(update);
            let local = entry.follow.as_mut().map(|follow| &mut follow.local);
            update.apply(&mut entry.slot, entry.origin, &mut entry.carried, local);
        }
    }

    // The live room-space origin of the subspace that holds surface `id`, or `None` once the
    // surface has left the composition or while its following subspace has no place.
    pub(crate) fn surface_subspace_origin(&self, id: u64) -> Option<Pose> {
        self.inner
            .entries
            .borrow()
            .iter()
            .find(|e| {
                e.slot.id == id
                    && matches!(e.slot.kind, PanelKind::Surface(..))
                    && e.slot.ride != Ride::Hidden
            })
            .map(|e| e.origin)
    }
}
