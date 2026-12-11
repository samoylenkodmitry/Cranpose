// Reverse-z occlusion filtering for backdrops and blurred shadows covered by a
// later whole-pixel opaque solid rectangle in the same layer.

use smallvec::{SmallVec, smallvec};

use super::{DeviceRect, Event, FrameExecutor, LayerPass, layer_events, plan_backdrop};
use crate::{
    frame_graph::FrameCommandRecorder, opaque_prefix::opaque_solid_rects,
    render::blurred_shadow::shadow_coverage, scene::EffectLayer,
};

fn contains_rect(outer: DeviceRect, inner: DeviceRect) -> bool {
    outer.x <= inner.x
        && outer.y <= inner.y
        && outer.x + outer.width >= inner.x + inner.width
        && outer.y + outer.height >= inner.y + inner.height
}

fn is_occluded(
    z: usize,
    bounds: DeviceRect,
    occluders: &[(usize, DeviceRect)],
    effects: &[EffectLayer],
    reader_barrier_z: Option<usize>,
    live_readers: &[(usize, DeviceRect)],
) -> bool {
    let bounds = bounds.snap_out();
    occluders.iter().any(|&(occ_z, occ_rect)| {
        occ_z > z
            && reader_barrier_z.is_none_or(|barrier| occ_z < barrier)
            && contains_rect(occ_rect, bounds)
            && !effects
                .iter()
                .any(|effect| effect.z_start < occ_z && effect.z_end > z)
            && !live_readers.iter().any(|&(reader_z, reader_rect)| {
                reader_z <= occ_z && reader_rect.intersect(bounds).is_some()
            })
    })
}

#[expect(clippy::multiple_inherent_impl, reason = "occlusion pass in its file")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    pub(super) fn visible_events(
        &self,
        pass: &LayerPass<'_>,
        cover_z: usize,
        capture_bounds: Option<DeviceRect>,
    ) -> Vec<(usize, Event)> {
        let layer = pass.layer;
        let mut events = layer_events(layer);
        events.retain(|(z, _)| *z >= cover_z);
        if events.is_empty() || layer.children().iter().any(|child| !child.mesh.is_empty()) {
            return events;
        }
        let occluders = opaque_solid_rects(layer, cover_z, pass.scale);
        if occluders.is_empty() {
            return events;
        }
        let window = pass.window();
        let effects = layer.effect_layers();
        let max_texture_dim = self.renderer.max_texture_dim();
        let mut keep: SmallVec<[bool; 64]> = smallvec![true; events.len()];
        let mut live_readers: SmallVec<[(usize, DeviceRect); 8]> = SmallVec::new();
        let mut reader_barrier_z: Option<usize> = None;

        for (index, &(z, ref event)) in events.iter().enumerate().rev() {
            match *event {
                Event::Backdrop(backdrop_index) => {
                    if self.renderer.ablation.stages {
                        continue;
                    }
                    let backdrop = &layer.backdrop_layers()[backdrop_index];
                    let Some(item) =
                        plan_backdrop(backdrop, z, pass.scale, &window, capture_bounds)
                    else {
                        keep[index] = false;
                        continue;
                    };
                    let painted = item.support.unwrap_or(item.visible);
                    if is_occluded(
                        z,
                        painted,
                        &occluders,
                        effects,
                        reader_barrier_z,
                        &live_readers,
                    ) {
                        keep[index] = false;
                    } else {
                        live_readers.push((z, item.capture_rect.snap_out()));
                    }
                }
                Event::Shadow(shadow_index) => {
                    let shadow = &layer.shadow_draws()[shadow_index];
                    let Some(coverage) =
                        shadow_coverage(shadow, pass.scale, &window, max_texture_dim)
                    else {
                        keep[index] = false;
                        continue;
                    };
                    if is_occluded(
                        z,
                        coverage,
                        &occluders,
                        effects,
                        reader_barrier_z,
                        &live_readers,
                    ) {
                        keep[index] = false;
                    }
                }
                Event::Effect(_) => {}
                Event::Child(child_index) => {
                    let child = &layer.children()[child_index];
                    if layer.reads_backdrop(child) {
                        reader_barrier_z = Some(z);
                    }
                }
            }
        }

        let mut cursor = 0;
        events.retain(|_| {
            let visible = keep[cursor];
            cursor += 1;
            visible
        });
        events
    }
}
