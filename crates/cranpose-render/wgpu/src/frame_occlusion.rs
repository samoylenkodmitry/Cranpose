// Reverse-z occlusion filtering for backdrops and blurred shadows covered by a
// later whole-pixel opaque solid rectangle in the same layer.

use cranpose_ui_graphics::{RenderEffect, expand_rect};

use super::{
    ChildLayer, DeviceRect, Event, FrameExecutor, LayerPass, Window, child_device_rect, child_snap,
    child_visible, composites_nothing, plan_backdrop, scene_bounds, union_rect,
};
use crate::{
    frame_graph::FrameCommandRecorder, opaque_prefix::opaque_solid_rects,
    render::blurred_shadow::shadow_coverage, scene::EffectLayer, scenes::SceneView,
};

// The layer's children, backdrops, effects and surface shadows by z, a
// backdrop first, then a shadow, an effect and a child at one z.
fn layer_events_into(
    layer: SceneView<'_>,
    events: &mut Vec<(usize, Event)>,
    indices: &mut Vec<usize>,
) {
    events.clear();
    for (index, child) in layer.children().iter().enumerate() {
        events.push((child.z_index, Event::Child(index)));
    }
    for (index, backdrop) in layer.backdrop_layers().iter().enumerate() {
        events.push((backdrop.z_index, Event::Backdrop(index)));
    }
    for (index, effect) in layer.effect_layers().iter().enumerate() {
        events.push((effect.z_start, Event::Effect(index)));
    }
    for (index, shadow) in layer.shadow_draws().iter().enumerate() {
        if shadow.requires_surface() {
            events.push((shadow.z_index, Event::Shadow(index)));
        }
    }
    let key = |&(z, event): &(usize, Event)| {
        let order = match event {
            Event::Backdrop(_) => 0,
            Event::Shadow(_) => 1,
            Event::Effect(_) => 2,
            Event::Child(_) => 3,
        };
        (z, order)
    };
    cranpose_ui_graphics::shared_sort::sort_by_with_scratch(events, indices, |a, b| {
        key(a).cmp(&key(b))
    });
    indices.clear();
}

fn contains_rect(outer: DeviceRect, inner: DeviceRect) -> bool {
    outer.x <= inner.x
        && outer.y <= inner.y
        && outer.x + outer.width >= inner.x + inner.width
        && outer.y + outer.height >= inner.y + inner.height
}

pub(super) fn is_rect_occluded(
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

enum ChildBounds {
    Empty,
    Bounded(DeviceRect),
    Unknown,
}

fn child_painted_bounds(
    layer: SceneView<'_>,
    child: &ChildLayer,
    scale: f32,
    window: &Window,
) -> ChildBounds {
    let snap = child_snap(child, scale);
    let content = layer.content(child);
    let padding = layer
        .effect(child)
        .map_or(0.0, RenderEffect::output_padding);
    let local = if child.corner_radii.is_some() {
        Some(child.local_bounds)
    } else if content.children().is_empty()
        && content.effect_layers().is_empty()
        && content.backdrop_layers().is_empty()
    {
        union_rect(
            Some(child.local_bounds),
            scene_bounds(content, scale * child.surface_scale),
        )
    } else if let Some(clip) = child.clip {
        return match window.cut(DeviceRect::from_logical(
            clip.translate(snap.x, snap.y),
            scale,
        )) {
            Some(rect) => ChildBounds::Bounded(rect),
            None => ChildBounds::Empty,
        };
    } else {
        return ChildBounds::Unknown;
    };
    let Some(local) = local else {
        return ChildBounds::Empty;
    };
    let reach = child_device_rect(child, expand_rect(local, padding), snap, scale);
    match child_visible(child, reach, snap, scale, window) {
        Some(rect) => ChildBounds::Bounded(rect),
        None => ChildBounds::Empty,
    }
}

// The lists `visible_events` fills and clears again, kept across frames.
#[derive(Default)]
pub(super) struct OcclusionScratch {
    occluders: Vec<(usize, DeviceRect)>,
    live_readers: Vec<(usize, DeviceRect)>,
    // Sorting finishes before the hidden events need their indices.
    event_indices: Vec<usize>,
}

#[expect(clippy::multiple_inherent_impl, reason = "occlusion pass in its file")]
impl<C: FrameCommandRecorder> FrameExecutor<'_, '_, C> {
    pub(super) fn visible_events_into(
        &mut self,
        pass: &LayerPass<'_>,
        cover_z: usize,
        capture_bounds: Option<DeviceRect>,
        events: &mut Vec<(usize, Event)>,
    ) {
        let layer = pass.layer;
        layer_events_into(
            layer,
            events,
            &mut self.renderer.stage_side_scratch.occlusion.event_indices,
        );
        events.retain(|(z, _)| *z >= cover_z);
        let Some(&(lowest_z, _)) = events.first() else {
            return;
        };
        if layer
            .children()
            .iter()
            .any(|child| !layer.mesh(child).is_empty())
        {
            return;
        }
        let mut scratch = std::mem::take(&mut self.renderer.stage_side_scratch.occlusion);
        // A rectangle below every event hides none of them.
        opaque_solid_rects(layer, lowest_z, pass.scale, &mut scratch.occluders);
        if !scratch.occluders.is_empty() {
            self.hide_occluded(pass, capture_bounds, events, &mut scratch);
            let mut index = 0;
            events.retain(|_| {
                let hidden = scratch.event_indices.last() == Some(&index);
                if hidden {
                    scratch.event_indices.pop();
                }
                index += 1;
                !hidden
            });
        }
        scratch.occluders.clear();
        scratch.live_readers.clear();
        scratch.event_indices.clear();
        self.renderer.stage_side_scratch.occlusion = scratch;
    }

    // Pushes onto `scratch.event_indices` the events that draw nothing or that a
    // later opaque rectangle of `scratch.occluders` covers.
    fn hide_occluded(
        &self,
        pass: &LayerPass<'_>,
        capture_bounds: Option<DeviceRect>,
        events: &[(usize, Event)],
        scratch: &mut OcclusionScratch,
    ) {
        let layer = pass.layer;
        let window = pass.window();
        let effects = layer.effect_layers();
        let max_texture_dim = self.renderer.max_texture_dim();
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
                        scratch.event_indices.push(index);
                        continue;
                    };
                    let painted = item.support.unwrap_or(item.visible);
                    if is_rect_occluded(
                        z,
                        painted,
                        &scratch.occluders,
                        effects,
                        reader_barrier_z,
                        &scratch.live_readers,
                    ) {
                        scratch.event_indices.push(index);
                    } else {
                        scratch.live_readers.push((z, item.capture_rect.snap_out()));
                    }
                }
                Event::Shadow(shadow_index) => {
                    let shadow = &layer.shadow_draws()[shadow_index];
                    let Some(coverage) =
                        shadow_coverage(shadow, pass.scale, &window, max_texture_dim)
                    else {
                        scratch.event_indices.push(index);
                        continue;
                    };
                    if is_rect_occluded(
                        z,
                        coverage,
                        &scratch.occluders,
                        effects,
                        reader_barrier_z,
                        &scratch.live_readers,
                    ) {
                        scratch.event_indices.push(index);
                    }
                }
                Event::Effect(_) => {}
                Event::Child(child_index) => {
                    let child = &layer.children()[child_index];
                    if layer.reads_backdrop(child) {
                        reader_barrier_z = Some(z);
                        continue;
                    }
                    if composites_nothing(layer, child) {
                        scratch.event_indices.push(index);
                        continue;
                    }
                    match child_painted_bounds(layer, child, pass.scale, &window) {
                        ChildBounds::Empty => scratch.event_indices.push(index),
                        ChildBounds::Bounded(painted)
                            if is_rect_occluded(
                                z,
                                painted,
                                &scratch.occluders,
                                effects,
                                reader_barrier_z,
                                &scratch.live_readers,
                            ) =>
                        {
                            scratch.event_indices.push(index);
                        }
                        ChildBounds::Bounded(_) | ChildBounds::Unknown => {}
                    }
                }
            }
        }
    }
}
