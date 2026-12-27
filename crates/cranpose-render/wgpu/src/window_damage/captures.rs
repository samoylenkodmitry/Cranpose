// What a frame's backdrops read and write, in window pixels: a changed pixel
// a backdrop reads changes every pixel it writes, and a backdrop drawn again
// reads the page beneath it again, which must be drawn again then too.

use cranpose_render_common::{geometry::align_capture_to_blur_grid, graph::ProjectiveTransform};
use cranpose_ui_graphics::{
    Rect, RenderEffect, effect_capture_rect, expand_rect, float::is_finite_positive,
};
use smallvec::SmallVec;

use super::{
    super::{MAX_RESOLVE_DEPTH, clipped, composites_nothing, occlusion::is_rect_occluded},
    DamageRects, DeviceRect, snap_delta, window_rect,
};
use crate::{
    collect::{ChildExtras, ChildLayer},
    opaque_prefix::opaque_solid_rects,
    scenes::SceneView,
};

/// What one backdrop reads and writes, in window pixels.
#[derive(Clone, Copy)]
pub(crate) struct Capture {
    reads: DeviceRect,
    writes: DeviceRect,
}

// Where a layer's content lands in the window.
#[derive(Clone, Copy)]
struct Place {
    // From the layer's logical space to window pixels.
    to_window: ProjectiveTransform,
    // The window pixels the layer's clips leave.
    clip: DeviceRect,
    // The device pixels per logical unit the layer is drawn at.
    scale: f32,
    depth: usize,
}

impl Place {
    // The window pixels `rect` of the layer's space may touch: a pixel of
    // the layer's raster and a window pixel past it all around, for the
    // filtering and snapping between them.
    fn reach(&self, rect: Rect) -> DeviceRect {
        let bounds = self
            .to_window
            .bounds_for_rect(expand_rect(rect, 1.0 / self.scale));
        DeviceRect {
            x: bounds.x,
            y: bounds.y,
            width: bounds.width,
            height: bounds.height,
        }
        .expand(1.0)
    }

    fn window(&self, rect: Rect) -> Option<DeviceRect> {
        self.reach(rect).intersect(self.clip)
    }
}

/// Puts the captures of the frame drawn from `root` at `scale` into a
/// window of `viewport` into `captures`; false when the frame holds what
/// they cannot describe.
pub(crate) fn collect(
    root: SceneView<'_>,
    (scale, viewport): (f32, (u32, u32)),
    captures: &mut Vec<Capture>,
) -> bool {
    let window = window_rect(viewport);
    let place = Place {
        to_window: ProjectiveTransform::uniform_scale(scale),
        clip: window,
        scale,
        depth: 0,
    };
    if !layer(root, &place, captures) {
        return false;
    }
    captures.retain_mut(|capture| {
        let Some(writes) = capture.writes.intersect(window) else {
            return false;
        };
        capture.writes = writes;
        capture.reads = capture.reads.intersect(window).unwrap_or(writes);
        true
    });
    true
}

fn logical_capture_rect(
    effect: &RenderEffect,
    visible: Rect,
    layer_rect: Rect,
    scale: f32,
) -> Rect {
    let scale = if is_finite_positive(scale) {
        scale
    } else {
        1.0
    };
    let to_device = |rect: Rect| Rect {
        x: rect.x * scale,
        y: rect.y * scale,
        width: rect.width * scale,
        height: rect.height * scale,
    };
    let visible_device = to_device(visible);
    let layer_device = to_device(layer_rect);
    let captured = align_capture_to_blur_grid(
        effect,
        layer_device,
        effect_capture_rect(effect, visible_device, layer_device, scale),
    );
    Rect {
        x: captured.x / scale,
        y: captured.y / scale,
        width: captured.width / scale,
        height: captured.height / scale,
    }
}

fn layer(layer: SceneView<'_>, place: &Place, captures: &mut Vec<Capture>) -> bool {
    if place.depth >= MAX_RESOLVE_DEPTH {
        return false;
    }
    collect_backdrops(layer, place, captures);
    layer
        .children()
        .iter()
        .all(|child| self::child(layer, child, place, captures))
}

fn layer_occluders(
    layer: SceneView<'_>,
    scale: f32,
) -> (Vec<(usize, DeviceRect)>, SmallVec<[usize; 8]>) {
    let mut occluders = Vec::new();
    let can_occlude = layer
        .children()
        .iter()
        .all(|child| layer.mesh(child).is_empty());
    if can_occlude
        && let Some(min_z) = layer
            .backdrop_layers()
            .iter()
            .filter(|b| b.alpha != 0.0)
            .map(|b| b.z_index)
            .min()
    {
        opaque_solid_rects(layer, min_z, scale, &mut occluders);
    }
    let reader_children_z = if occluders.is_empty() {
        SmallVec::new()
    } else {
        layer
            .children()
            .iter()
            .filter(|c| layer.reads_backdrop(c))
            .map(|c| c.z_index)
            .collect()
    };
    (occluders, reader_children_z)
}

fn spread_layer_effects(
    layer: SceneView<'_>,
    place: &Place,
    backdrop_z: usize,
    captures: &mut [Capture],
) {
    for effect in layer.effect_layers() {
        if (effect.z_start..effect.z_end).contains(&backdrop_z) {
            let snap = snap_delta(effect.snap_anchor, place.scale);
            let padding = effect
                .effect
                .as_ref()
                .map_or(0.0, RenderEffect::output_padding);
            let written = expand_rect(effect.rect.translate(snap.x, snap.y), padding);
            let clip = effect.clip.map(|clip| clip.translate(snap.x, snap.y));
            if let Some(writes) = clipped(written, clip).and_then(|rect| place.window(rect)) {
                spread(captures, writes);
            }
        }
    }
}

fn collect_backdrops(layer: SceneView<'_>, place: &Place, captures: &mut Vec<Capture>) {
    let backdrops = layer.backdrop_layers();
    if backdrops.is_empty() {
        return;
    }
    let (occluders, reader_children_z) = layer_occluders(layer, place.scale);
    let mut live_readers: SmallVec<[(usize, DeviceRect); 8]> = SmallVec::new();
    for backdrop in backdrops.iter().rev().filter(|layer| layer.alpha != 0.0) {
        let snap = snap_delta(backdrop.snap_anchor, place.scale);
        let rect = backdrop.rect.translate(snap.x, snap.y);
        let reach = expand_rect(rect, backdrop.effect.output_padding());
        let clip = backdrop.clip.map(|clip| clip.translate(snap.x, snap.y));
        let Some(visible) = clipped(reach, clip) else {
            continue;
        };
        let reads = logical_capture_rect(&backdrop.effect, visible, rect, place.scale);
        if !occluders.is_empty() {
            let painted_device = DeviceRect::from_logical(visible, place.scale);
            let reader_barrier_z = reader_children_z
                .iter()
                .copied()
                .filter(|&z| z >= backdrop.z_index)
                .min();
            if is_rect_occluded(
                backdrop.z_index,
                painted_device,
                &occluders,
                layer.effect_layers(),
                reader_barrier_z,
                &live_readers,
            ) {
                continue;
            }
            live_readers.push((
                backdrop.z_index,
                DeviceRect::from_logical(reads, place.scale).snap_out(),
            ));
        }
        let first = captures.len();
        captures.push(Capture {
            reads: place.reach(reads),
            writes: place.reach(visible),
        });
        // An effect range around the backdrop spreads a change of it
        // over all the effect writes.
        spread_layer_effects(layer, place, backdrop.z_index, &mut captures[first..]);
    }
}

fn child(
    parent: SceneView<'_>,
    child: &ChildLayer,
    place: &Place,
    captures: &mut Vec<Capture>,
) -> bool {
    if !parent.reads_backdrop(child) || composites_nothing(parent, child) {
        return true;
    }
    let extras = parent.extras(child);
    if extras.is_some_and(|extras| !extras.mesh.is_empty()) {
        return false;
    }
    let Some(clip) = child.clip.map_or(Some(place.clip), |clip| {
        place.reach(clip).intersect(place.clip)
    }) else {
        return true;
    };
    let inner = Place {
        to_window: child.transform.then(place.to_window),
        clip,
        scale: place.scale * child.surface_scale,
        depth: place.depth + 1,
    };
    let first = captures.len();
    if !layer(parent.content(child), &inner, captures) {
        return false;
    }
    let output = match extras.and_then(ChildExtras::backdrop_read) {
        Some((backdrop, _)) => {
            let output = backdrop.output_padding();
            let written = expand_rect(child.local_bounds, output);
            let reads = logical_capture_rect(backdrop, written, child.local_bounds, inner.scale);
            captures.push(Capture {
                reads: inner.reach(reads),
                writes: inner.reach(written),
            });
            output
        }
        None => 0.0,
    };
    // An effect spreads a change of what lies inside over all the child
    // writes; what its content draws past its bounds is not known here, so
    // that is all the child may write within its clips.
    if let Some(effect) = extras.and_then(|extras| extras.effect.as_ref()) {
        let padding = effect.input_padding() + effect.output_padding();

        let writes = if child.corner_radii.is_some() {
            inner.window(expand_rect(child.local_bounds, padding + output))
        } else {
            Some(inner.clip)
        };
        if let Some(writes) = writes {
            spread(&mut captures[first..], writes);
        }
    }
    true
}

fn spread(captures: &mut [Capture], writes: DeviceRect) {
    for capture in captures {
        capture.writes = capture.writes.union(writes);
    }
}

/// Grows `damage` by all that each capture touching it reads and writes,
/// until no capture touches more.
pub(crate) fn widen(captures: &[Capture], damage: &mut DamageRects) {
    // Merge overlapping touched captures into clusters before insertion so a
    // dense grid of backdrops does not shatter damage into sliver rects.
    let mut clusters: SmallVec<[DeviceRect; 8]> = SmallVec::new();
    loop {
        clusters.clear();
        for capture in captures {
            let touched = damage.meets(capture.reads)
                || damage.meets(capture.writes)
                || clusters.iter().any(|c| {
                    c.intersect(capture.reads).is_some() || c.intersect(capture.writes).is_some()
                });
            if !touched {
                continue;
            }
            let both = capture.reads.union(capture.writes).snap_out();
            if damage.covers_rect(both) {
                continue;
            }
            let mut merged = both;
            let mut i = 0;
            while i < clusters.len() {
                if clusters[i].intersect(merged).is_some() {
                    merged = merged.union(clusters.swap_remove(i));
                    i = 0;
                } else {
                    i += 1;
                }
            }
            clusters.push(merged);
        }
        if clusters.is_empty() {
            break;
        }
        let mut grew = false;
        for &cluster in &clusters {
            if !damage.covers_rect(cluster) {
                damage.add(cluster);
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
}
