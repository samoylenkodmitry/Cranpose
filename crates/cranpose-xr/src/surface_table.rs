//! Tracks swapchains owned by surface panels and resolves borrowed views onto them.
//!
//! Only a surface panel with `SurfaceOrigin::Own` creates and owns a swapchain. A view with
//! `SurfaceOrigin::Shared(key)` borrows the matching owner's swapchain while the owner lives and
//! resolves to nothing once the owner leaves.

use crate::space::{PanelKind, PanelSlot, SurfaceKey, SurfaceOrigin, SurfacePicture};

struct Entry<S> {
    owner_id: u64,
    surface_key: Option<SurfaceKey>,
    size: (u32, u32),
    // `None` when the runtime could not make the swapchain, so the panel shows nothing.
    swapchain: Option<S>,
}

pub(crate) struct SurfaceTable<S> {
    entries: Vec<Entry<S>>,
}

fn is_owner(slot: &PanelSlot) -> bool {
    matches!(
        slot.kind,
        PanelKind::Surface(SurfacePicture {
            origin: SurfaceOrigin::Own,
            ..
        })
    )
}

impl<S> SurfaceTable<S> {
    pub(crate) fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    // Drops swapchains whose owning surface panel left, and creates one swapchain for each new
    // owning surface panel. Borrowed views never create or retain swapchains.
    pub(crate) fn sync(
        &mut self,
        panels: &[PanelSlot],
        density: f32,
        mut create: impl FnMut(u64, (u32, u32)) -> Option<(S, SurfaceKey)>,
    ) {
        self.entries.retain(|entry| {
            panels
                .iter()
                .any(|slot| slot.id == entry.owner_id && is_owner(slot))
        });
        for slot in panels.iter().filter(|slot| is_owner(slot)) {
            if self.entries.iter().any(|entry| entry.owner_id == slot.id) {
                continue;
            }
            // The producer picks the size of its buffers. This one fills the panel at `density`.
            let [width, height] = slot.size().map(|dp| surface_pixels(dp, density));
            let (swapchain, surface_key) = match create(slot.id, (width, height)) {
                Some((swapchain, key)) => (Some(swapchain), Some(key)),
                None => (None, None),
            };
            self.entries.push(Entry {
                owner_id: slot.id,
                surface_key,
                size: (width, height),
                swapchain,
            });
        }
    }

    // Returns the swapchain, declared size and picture settings for an owning surface panel or a
    // borrowed view whose owner still lives.
    pub(crate) fn resolve(&self, slot: &PanelSlot) -> Option<(&S, (u32, u32), SurfacePicture)> {
        let PanelKind::Surface(picture) = slot.kind else {
            return None;
        };
        let entry = match picture.origin {
            SurfaceOrigin::Own => self.entries.iter().find(|entry| entry.owner_id == slot.id),
            SurfaceOrigin::Shared(key) => self
                .entries
                .iter()
                .find(|entry| entry.surface_key == Some(key)),
        }?;
        Some((entry.swapchain.as_ref()?, entry.size, picture))
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "panel pixel extent is clamped to at least 1 and fits u32"
)]
fn surface_pixels(dp: f32, density: f32) -> u32 {
    (dp * density).round().max(1.0) as u32
}

#[cfg(test)]
#[path = "tests/surface_table_tests.rs"]
mod tests;
