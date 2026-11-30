//! Tracks swapchains owned by surface panels and resolves borrowed views onto them.
//!
//! Only a surface panel with `SurfaceOrigin::Own` creates and owns a swapchain. A view with
//! `SurfaceOrigin::Shared(key)` borrows the matching owner's swapchain while the owner lives and
//! resolves to nothing once the owner leaves.

use crate::space::{PanelKind, PanelSlot, SurfaceKey, SurfaceOrigin, SurfacePicture};

// Pixel density and runtime swapchain dimension ceiling used when declaring surface swapchains.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SurfaceSpec {
    pub(crate) density: f32,
    pub(crate) max_size: (u32, u32),
}

struct Entry<S> {
    owner_id: u64,
    surface_key: Option<SurfaceKey>,
    // Declared swapchain dimensions in pixels, as last accepted by the runtime.
    size: (u32, u32),
    // Last target size whose runtime update failed or was unsupported, so frames do not retry it.
    attempted_size: Option<(u32, u32)>,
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

    // Drops swapchains whose owning surface panel left, updates declared dimensions of live
    // swapchains whose producer reported a new buffer size, and creates one swapchain for each new
    // owning surface panel clamped to the runtime limit. Borrowed views never create or retain
    // swapchains.
    pub(crate) fn sync(
        &mut self,
        panels: &[PanelSlot],
        spec: SurfaceSpec,
        mut create: impl FnMut(u64, (u32, u32)) -> Option<(S, SurfaceKey)>,
        mut update: impl FnMut(&mut S, (u32, u32)) -> bool,
        mut producer_size: impl FnMut(&S) -> Option<[u32; 2]>,
    ) {
        self.entries.retain(|entry| {
            panels
                .iter()
                .any(|slot| slot.id == entry.owner_id && is_owner(slot))
        });
        for entry in &mut self.entries {
            let Some(swapchain) = entry.swapchain.as_mut() else {
                continue;
            };
            let Some([width, height]) = producer_size(swapchain) else {
                continue;
            };
            if width == 0 || height == 0 {
                continue;
            }
            let target = clamp_size((width, height), spec.max_size);
            if target == entry.size || entry.attempted_size == Some(target) {
                continue;
            }
            if update(swapchain, target) {
                entry.size = target;
                entry.attempted_size = None;
            } else {
                entry.attempted_size = Some(target);
            }
        }
        for slot in panels.iter().filter(|slot| is_owner(slot)) {
            if self.entries.iter().any(|entry| entry.owner_id == slot.id) {
                continue;
            }
            // Start at the panel's pixel extent clamped to the runtime ceiling until the producer
            // reports its own buffer dimensions.
            let [width, height] = slot.size().map(|dp| surface_pixels(dp, spec.density));
            let size = clamp_size((width, height), spec.max_size);
            let (swapchain, surface_key) = match create(slot.id, size) {
                Some((swapchain, key)) => (Some(swapchain), Some(key)),
                None => (None, None),
            };
            self.entries.push(Entry {
                owner_id: slot.id,
                surface_key,
                size,
                attempted_size: None,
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

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "panel pixel extent is clamped to 1..=u32::MAX"
)]
fn surface_pixels(dp: f32, density: f32) -> u32 {
    if !dp.is_finite() || !density.is_finite() {
        return 1;
    }
    (f64::from(dp) * f64::from(density))
        .round()
        .clamp(1.0, f64::from(u32::MAX)) as u32
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "scaled extent is clamped to 1..=limit"
)]
fn clamp_size(size: (u32, u32), limit: (u32, u32)) -> (u32, u32) {
    let (width, height) = (size.0.max(1), size.1.max(1));
    let (max_width, max_height) = limit;
    if max_width == 0 || max_height == 0 || (width <= max_width && height <= max_height) {
        return (width, height);
    }
    let scale =
        (f64::from(max_width) / f64::from(width)).min(f64::from(max_height) / f64::from(height));
    let clamped_width = ((f64::from(width) * scale).round() as u32).clamp(1, max_width);
    let clamped_height = ((f64::from(height) * scale).round() as u32).clamp(1, max_height);
    (clamped_width, clamped_height)
}

#[cfg(test)]
#[path = "tests/surface_table_tests.rs"]
mod tests;
