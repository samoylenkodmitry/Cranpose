// Hashes of what a record draws, for keying the pixels a renderer keeps.

use std::hash::{Hash, Hasher};

use cranpose_ui_graphics::{
    BlendMode, ColorFilter, FxHasher, GraphicsLayer, Point, Rect, RenderEffect, RenderHash,
};

#[cfg(feature = "window-damage")]
use super::RecordKind;
use super::{ItemRef, LayerRef};
use crate::{
    graph::{DrawPrimitiveNode, DrawRunNode, ProjectiveTransform, TextPrimitiveNode},
    layer_composition::{layer_composite_params, local_content_layer_for},
    raster_cache::LayerRasterCacheHashes,
};

#[derive(Clone, Copy)]
enum MotionHash {
    Included,
    Ignored,
}

pub(super) fn raster_cache_hashes(layer: LayerRef<'_>) -> LayerRasterCacheHashes {
    LayerRasterCacheHashes {
        target_content: finish_hash(|state| {
            hash_content(layer, state, true, MotionHash::Included);
        }),
        effect: hash_optional_render_effect(layer.effect()),
    }
}

pub(super) fn translated_target_content_hash(layer: LayerRef<'_>) -> u64 {
    finish_hash(|state| hash_content(layer, state, true, MotionHash::Ignored))
}

pub(super) fn motion_source_content_hash(layer: LayerRef<'_>) -> u64 {
    finish_hash(|state| hash_content(layer, state, false, MotionHash::Included))
}

// What a record drew of its own before a step rewrote it, for the step to
// tell whether that changed. An unchanged record skips `note_content_change`,
// which would trip `content_churns`. Without `window-damage` no caller reads
// `content_churns`: each rewrite then counts as a change, and draw hashing
// stays unreferenced in firmware builds.
#[derive(Clone, Copy, Default)]
pub(crate) enum OwnDrawsStamp {
    // The step noted a content change of the record before it rewrote it,
    // which covers its own draws.
    #[default]
    Noted,
    // The record draws nothing of its own, before the step and after it.
    #[cfg(feature = "window-damage")]
    Undrawn,
    // A hash of the record's own draws.
    #[cfg(feature = "window-damage")]
    Drawn(u64),
    // The record may draw something of its own.
    #[cfg(not(feature = "window-damage"))]
    Unread,
}

impl OwnDrawsStamp {
    // The stamp of `layer` before a step. `draws` tells whether the record
    // draws anything of its own before the step or after it.
    #[inline]
    pub(crate) fn of(layer: LayerRef<'_>, draws: impl FnOnce() -> bool) -> Self {
        #[cfg(feature = "window-damage")]
        {
            if draws() {
                Self::Drawn(finish_hash(|state| hash_own_draws(layer, state)))
            } else {
                Self::Undrawn
            }
        }
        #[cfg(not(feature = "window-damage"))]
        {
            let _ = (layer, draws);
            Self::Unread
        }
    }

    // Whether the step has yet to note a content change of `layer`, which
    // changed what it draws of its own since the stamp.
    pub(crate) fn changed(self, layer: LayerRef<'_>) -> bool {
        match self {
            Self::Noted => false,
            #[cfg(feature = "window-damage")]
            Self::Undrawn => false,
            #[cfg(feature = "window-damage")]
            Self::Drawn(before) => before != finish_hash(|state| hash_own_draws(layer, state)),
            #[cfg(not(feature = "window-damage"))]
            Self::Unread => {
                let _ = layer;
                true
            }
        }
    }

    pub(crate) fn is_noted(self) -> bool {
        matches!(self, Self::Noted)
    }
}

#[cfg(feature = "window-damage")]
fn hash_own_draws<H: Hasher>(layer: LayerRef<'_>, state: &mut H) {
    let mut position = 0usize;
    layer.for_each_non_owned_item(|raw| {
        if let Some(child_id) = raw.as_child() {
            let child = LayerRef::new(layer.store, child_id);
            if child.kind() == RecordKind::DrawGroup {
                position.hash(state);
                3u8.hash(state);
                hash_projective_transform(child.transform_to_parent(), state);
                hash_optional_rect(child.shadow_clip(), state);
                hash_child_composite(child.graphics_layer(), state);
                hash_content(child, state, true, MotionHash::Included);
            }
        } else {
            position.hash(state);
            hash_own_item(ItemRef::of(layer.store, raw), state);
        }
        position += 1;
    });
    position.hash(state);
}

fn hash_own_item<H: Hasher>(item: ItemRef<'_>, state: &mut H) -> bool {
    match item {
        ItemRef::Draw(draw) => {
            0u8.hash(state);
            hash_draw(draw, state);
        }
        ItemRef::Text(text) => {
            1u8.hash(state);
            hash_text(text, state);
        }
        ItemRef::Run(run) => {
            2u8.hash(state);
            hash_run(run, state);
        }
        ItemRef::Shape(shape) => {
            5u8.hash(state);
            shape.print().hash(state);
        }
        ItemRef::Layer(_) | ItemRef::Leaf(_) => return false,
    }
    true
}

// A hash of what an own draw of a record draws; `None` for a child.
#[cfg(feature = "window-damage")]
pub(super) fn own_draw_print(item: ItemRef<'_>) -> Option<u64> {
    let print = match item {
        ItemRef::Draw(draw) => finish_hash(|state| hash_draw(draw, state)),
        ItemRef::Text(text) => finish_hash(|state| hash_text(text, state)),
        ItemRef::Run(run) => finish_hash(|state| hash_run(run, state)),
        ItemRef::Shape(shape) => shape.print(),
        ItemRef::Layer(_) | ItemRef::Leaf(_) => return None,
    };
    Some(print)
}

fn hash_content<H: Hasher>(
    layer: LayerRef<'_>,
    state: &mut H,
    with_translated_offset: bool,
    motion: MotionHash,
) {
    layer.local_bounds().render_hash().hash(state);
    let translated = layer.translated_content_context();
    translated.hash(state);
    hash_optional_rect(layer.visual_clip_rect(), state);
    let local_layer = local_content_layer_for(layer.graphics_layer());
    hash_f32_bits(local_layer.alpha, state);
    hash_optional_color_filter(local_layer.color_filter.as_ref(), state);
    if matches!(motion, MotionHash::Included) {
        layer.motion_context_animated().hash(state);
    }
    if with_translated_offset && translated {
        hash_point(layer.translated_content_offset(), state);
    }
    hash_items(
        layer,
        translated.then(|| layer.translated_content_offset()),
        motion,
        state,
    );
}

fn hash_leaf_header<H: Hasher>(
    origin: Point,
    translated_offset: Option<Point>,
    node_rect: Rect,
    motion_animated: Option<bool>,
    state: &mut H,
) {
    4u8.hash(state);
    let offset = translated_offset.unwrap_or_default();
    hash_point(Point::new(origin.x - offset.x, origin.y - offset.y), state);
    node_rect.render_hash().hash(state);
    if let Some(animated) = motion_animated {
        animated.hash(state);
    }
}

fn hash_items<H: Hasher>(
    layer: LayerRef<'_>,
    translated_offset: Option<Point>,
    motion: MotionHash,
    state: &mut H,
) {
    layer.item_count().hash(state);
    let content_offset = layer.content_offset();
    for entry in layer.entries() {
        let item = match entry {
            super::LayerEntry::OwnedLeaf(leaf) => {
                let origin = leaf.origin();
                hash_leaf_header(
                    Point::new(origin.x + content_offset.x, origin.y + content_offset.y),
                    translated_offset,
                    leaf.node_rect(),
                    matches!(motion, MotionHash::Included).then(|| layer.motion_context_animated()),
                    state,
                );
                leaf.item_len().hash(state);
                for item in layer.items_in(leaf.item_range()) {
                    hash_own_item(item, state);
                }
                continue;
            }
            super::LayerEntry::Item(item) => item,
        };
        if hash_own_item(item, state) {
            continue;
        }
        match item {
            ItemRef::Draw(_) | ItemRef::Text(_) | ItemRef::Run(_) | ItemRef::Shape(_) => {}
            ItemRef::Layer(child) => {
                3u8.hash(state);
                hash_child_layer(child, translated_offset, motion, state);
            }
            ItemRef::Leaf(leaf) => {
                hash_leaf_header(
                    leaf.origin(),
                    translated_offset,
                    leaf.node_rect(),
                    matches!(motion, MotionHash::Included).then(|| leaf.motion_context_animated()),
                    state,
                );
                hash_items(leaf, None, motion, state);
            }
        }
    }
}

fn hash_child_layer<H: Hasher>(
    layer: LayerRef<'_>,
    parent_translated_offset: Option<Point>,
    motion: MotionHash,
    state: &mut H,
) {
    let transform = match parent_translated_offset {
        Some(offset) if offset != Point::default() => layer
            .transform_to_parent()
            .then(ProjectiveTransform::translation(-offset.x, -offset.y)),
        _ => layer.transform_to_parent(),
    };
    hash_projective_transform(transform, state);
    layer.translated_content_context().hash(state);
    hash_optional_rect(layer.shadow_clip(), state);
    hash_child_composite(layer.graphics_layer(), state);
    let content_hash = match motion {
        MotionHash::Included => layer.target_content_hash(),
        MotionHash::Ignored => layer.translated_target_content_hash(),
    };
    content_hash.hash(state);
}

fn finish_hash(write: impl FnOnce(&mut FxHasher)) -> u64 {
    let mut hasher = FxHasher::default();
    write(&mut hasher);
    hasher.finish()
}

// What a child layer's graphics layer adds to its parent's pixels: its
// shadow, clip, effects and how it composites.
fn hash_child_composite<H: Hasher>(layer: &GraphicsLayer, state: &mut H) {
    hash_f32_bits(layer.shadow_elevation, state);
    layer.ambient_shadow_color.render_hash().hash(state);
    layer.spot_shadow_color.render_hash().hash(state);
    hash_f32_bits(layer.scale, state);
    hash_f32_bits(layer.scale_x, state);
    hash_f32_bits(layer.scale_y, state);
    layer.shape.render_hash().hash(state);
    layer.clip.hash(state);
    hash_optional_render_effect_to(layer.render_effect.as_ref(), state);
    hash_optional_render_effect_to(layer.backdrop_effect.as_ref(), state);
    let (composite_alpha, blend_mode) =
        layer_composite_params(layer).unwrap_or((1.0, BlendMode::SrcOver));
    hash_f32_bits(composite_alpha, state);
    blend_mode.hash(state);
}

fn hash_run<H: Hasher>(run: &DrawRunNode, state: &mut H) {
    run.recording.fingerprint().hash(state);
    run.segments.start.hash(state);
    run.segments.end.hash(state);
}

fn hash_draw<H: Hasher>(draw: &DrawPrimitiveNode, state: &mut H) {
    hash_optional_rect(draw.clip, state);
    draw.primitive.render_hash().hash(state);
}

fn hash_text<H: Hasher>(text: &TextPrimitiveNode, state: &mut H) {
    text.rect().render_hash().hash(state);
    text.render_text.render_hash().hash(state);
    text.paint().style_hash.hash(state);
    hash_f32_bits(text.font_size(), state);
    text.overflow().hash(state);
    text.layout().id().hash(state);
    hash_optional_rect(text.clip(), state);
}

fn hash_projective_transform<H: Hasher>(transform: ProjectiveTransform, state: &mut H) {
    for row in transform.matrix() {
        for value in row {
            hash_f32_bits(value, state);
        }
    }
}

pub(super) fn hash_optional_render_effect(effect: Option<&RenderEffect>) -> u64 {
    finish_hash(|state| hash_optional_render_effect_to(effect, state))
}

fn hash_optional_render_effect_to<H: Hasher>(effect: Option<&RenderEffect>, state: &mut H) {
    match effect {
        Some(effect) => {
            1u8.hash(state);
            effect.render_hash().hash(state);
        }
        None => 0u8.hash(state),
    }
}

fn hash_optional_color_filter<H: Hasher>(filter: Option<&ColorFilter>, state: &mut H) {
    match filter {
        Some(filter) => {
            1u8.hash(state);
            filter.render_hash().hash(state);
        }
        None => 0u8.hash(state),
    }
}

fn hash_optional_rect<H: Hasher>(rect: Option<Rect>, state: &mut H) {
    match rect {
        Some(rect) => {
            1u8.hash(state);
            rect.render_hash().hash(state);
        }
        None => 0u8.hash(state),
    }
}

fn hash_point<H: Hasher>(point: Point, state: &mut H) {
    hash_f32_bits(point.x, state);
    hash_f32_bits(point.y, state);
}

fn hash_f32_bits<H: Hasher>(value: f32, state: &mut H) {
    value.to_bits().hash(state);
}
