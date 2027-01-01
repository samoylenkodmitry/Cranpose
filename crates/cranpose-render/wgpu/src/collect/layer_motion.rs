// The raster scales of animated layers, held from frame to frame while
// their content stays.

use cranpose_core::{NodeId, RecordRef, SceneUpdate, collections::map::HashMap};
use cranpose_render_common::{
    graph::CachePolicy,
    scene_store::{LayerRef, SceneStore},
};
use cranpose_ui_graphics::float::is_finite_positive;

use super::{MeshChildren, rigid_snap::ContentMotion};

// The key of what `layer` draws. A layer whose content changed in update
// `update` and in the one before gets a key of this update alone instead
// of a hash of its content: the content is new, so the cache treats it as
// it treats content that changes, without the hashing.
pub(super) fn content_key(layer: LayerRef<'_>, motion: ContentMotion, update: SceneUpdate) -> u64 {
    const CHURN_SALT: u64 = 0x6a09_e667_f3bc_c909;
    if layer.content_churns(update) {
        let number = u64::from(update.since(SceneUpdate::default()));
        return number.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ CHURN_SALT;
    }
    match motion {
        ContentMotion::Translated => layer.translated_target_content_hash(),
        ContentMotion::Still => layer.target_content_hash(),
    }
}

// Mesh surfaces always render offscreen before the 3D pass reads them, so
// keeping their 2D texture avoids re-rendering static UI when the mesh or
// camera animates.
pub(super) fn surface_cache_policy(
    layer: LayerRef<'_>,
    mesh: Option<&MeshChildren>,
) -> CachePolicy {
    let policy = layer.cache_policy();
    if mesh.is_some() && !policy.keeps_pixels() {
        CachePolicy::Auto
    } else {
        policy
    }
}

pub(super) const ANIMATED_RASTER_STEPS_PER_OCTAVE: f32 = 8.0;
// How far from its own size, in steps, a layer that starts to scale takes a
// raster of its own size.
const OWN_SIZE_STEPS: f32 = 0.25;

#[derive(Default)]
pub(crate) struct LayerMotion {
    previous: HashMap<NodeId, Motion>,
    current: HashMap<NodeId, Motion>,
}

#[derive(Clone, Copy)]
struct Motion {
    record: RecordRef,
    content_hash: u64,
    scale: f32,
    held: HeldRaster,
}

// The raster scale of a layer's surface, and whether the layer may draw in
// place at its own scale instead.
#[derive(Clone, Copy)]
pub(super) struct HeldRaster {
    pub(super) surface: f32,
    pub(super) in_place: bool,
}

impl HeldRaster {
    pub(super) fn exact(scale: f32) -> Self {
        Self {
            surface: scale,
            in_place: true,
        }
    }

    // The raster of a layer that drew in place, or through its surface.
    pub(super) fn drawn(self, in_place: bool) -> Self {
        Self { in_place, ..self }
    }

    // The scale at which a layer of `scale` would draw in place.
    pub(super) fn own_scale(self, scale: f32) -> f32 {
        if self.in_place { scale } else { self.surface }
    }
}

impl LayerMotion {
    // The raster of `layer` at `scale` in update `update`. A layer rests on
    // the raster it holds last, so no raster comes from the scale that one
    // frame of a motion had: that scale depends on when the frame ran.
    pub(super) fn held_raster(
        &self,
        layer: LayerRef<'_>,
        (scale, cache_policy): (f32, CachePolicy),
        (content_hash, update): (u64, SceneUpdate),
    ) -> HeldRaster {
        let exact = HeldRaster::exact(scale);
        if !cache_policy.keeps_pixels() || !is_finite_positive(scale) {
            return exact;
        }
        let Some(previous) = layer.node_id().and_then(|id| self.previous.get(&id)) else {
            let starts =
                layer.started_to_change(update) && within_steps(1.0, scale, OWN_SIZE_STEPS);
            return HeldRaster {
                surface: if starts { 1.0 } else { scale },
                ..exact
            };
        };
        let moves = previous.scale.to_bits() != scale.to_bits();
        if previous.content_hash == content_hash {
            return HeldRaster {
                surface: held_raster_scale(previous.held.surface, scale),
                in_place: previous.held.in_place && !moves,
            };
        }
        let keeps = moves
            && !layer.content_churns(update)
            && within_steps(previous.held.surface, scale, 1.0);
        HeldRaster {
            surface: if keeps { previous.held.surface } else { scale },
            ..exact
        }
    }

    pub(super) fn record(
        &mut self,
        layer: LayerRef<'_>,
        (scale, held): (f32, HeldRaster),
        content_hash: u64,
    ) {
        let Some(node_id) = layer.node_id() else {
            return;
        };
        self.current.insert(
            node_id,
            Motion {
                record: layer.store().record_ref(layer.id()),
                content_hash,
                scale,
                held,
            },
        );
    }

    // Ends a frame whose walk left layers of `store` out: their scales stay
    // while their records stand.
    pub(super) fn end_culled_frame(&mut self, store: &SceneStore) {
        self.previous
            .retain(|_, motion| store.resolve(motion.record).is_some());
        self.previous.extend(self.current.drain());
    }

    pub(crate) fn end_frame(&mut self) {
        std::mem::swap(&mut self.previous, &mut self.current);
        self.current.clear();
    }
}

// Whether `raster` lies within `steps` steps of `scale`.
fn within_steps(raster: f32, scale: f32, steps: f32) -> bool {
    let reach = (steps / ANIMATED_RASTER_STEPS_PER_OCTAVE).exp2();
    raster * reach >= scale && raster <= scale * reach
}

fn held_raster_scale(held: f32, scale: f32) -> f32 {
    if held * (1.0 / ANIMATED_RASTER_STEPS_PER_OCTAVE).exp2() >= scale && held <= scale * 2.0 {
        held
    } else {
        animated_raster_scale(scale)
    }
}

pub(crate) fn animated_raster_scale(scale: f32) -> f32 {
    let step =
        (scale.log2() * ANIMATED_RASTER_STEPS_PER_OCTAVE).ceil() / ANIMATED_RASTER_STEPS_PER_OCTAVE;
    step.exp2().max(scale)
}
