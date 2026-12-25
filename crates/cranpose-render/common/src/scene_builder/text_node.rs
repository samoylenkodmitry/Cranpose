use std::sync::Arc;

use cranpose_core::{MemoryApplier, NodeId, RecordId};
use cranpose_ui::{DrawnText, Point, Rect, Size, TextOverflow};

use super::{
    SlicesView, SnapshotNodeData, TranslateAncestorContext, Wrapping,
    modifier_slices_have_origin_sinks,
    node_layer::GeometryPublish,
    publish_node_geometry, read_node_data,
    translate_layer::{apply_translated_container_placement, translated_write},
    translated_container,
};
use crate::{
    graph::TextPrimitiveNode,
    scene_store::{Item, ItemKind, RecordKind, SceneStore},
    text_paint::TextPaintCache,
};

pub(super) const TEXT_CLIP_PAD: f32 = 1.0;

// What a node draws of its text, read once for all that the scene asks of it.
pub(super) struct TextNodeParts {
    node_id: NodeId,
    // `None` when the node has no text, or no width to draw it in.
    drawn: Option<DrawnText>,
}

impl TextNodeParts {
    // The text `slices` of node `node_id` draw at `size`.
    #[inline]
    pub(super) fn of(node_id: NodeId, slices: &SlicesView<'_>, size: Size) -> Self {
        Self {
            node_id,
            drawn: slices.drawn_text(size).filter(|text| text.rect.width > 0.0),
        }
    }

    pub(super) fn draws_text(&self) -> bool {
        self.drawn.is_some()
    }
}

// Brings `container`, the layer of a leaf that drew its node's text and
// nothing else, to the node's layout in `data`, as a label a resize moves:
// writes the text into the text the layer drew and places the layer,
// recording nothing. `None` for any other layer, which the full update
// takes.
pub(super) fn translate_leaf_text(
    store: &mut SceneStore,
    container: RecordId,
    data: &SnapshotNodeData<'_>,
    ancestors: TranslateAncestorContext<'_>,
) -> Option<bool> {
    let slices = &data.modifier_slices;
    let leaf = data.children.is_empty() && !data.window_root && !slices.has_draws();
    if !leaf || !slices.has_text() || !text_alone(store.items(container)) {
        return None;
    }
    let layout_state = &data.layout_state;
    let Some(translated) = translated_container(
        store,
        container,
        layout_state,
        slices.general(),
        ancestors.inherited,
        Wrapping::Bare,
    ) else {
        return Some(false);
    };
    let before_own = translated.own_draws(store.layer(container), || true);
    let mut parts = TextNodeParts::of(translated.node_id, slices, layout_state.size());
    if !refresh_text_node(drawn_text(store, container)?, &mut parts) {
        return None;
    }
    // A label holds no records beneath it, so only its own slices publish.
    let parent_abs = if modifier_slices_have_origin_sinks(slices) {
        ancestors.parent_abs.resolve(store)
    } else {
        None
    };
    let layer = store.layer(container);
    publish_node_geometry(
        layout_state,
        slices.general(),
        layer.graphics_layer(),
        layer.local_bounds(),
        parent_abs,
        GeometryPublish::Publish,
        None,
    );
    store.set_content_offset(container, layout_state.content_offset());
    let offset = ancestors.inherited.parent_content_offset;
    apply_translated_container_placement(store, container, layout_state, offset);
    let write = translated_write(store, container, slices, None, before_own);
    store.write_translated(container, write);
    Some(true)
}

// Writes the text of the node of `layer`, a label a translated container
// keeps for a content change, where the label lies. `None` when the label
// no longer draws text alone, which leaves it to the walk beneath the
// container.
pub(super) fn retext_kept_leaf(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    layer: RecordId,
    children: TranslateAncestorContext<'_>,
) -> Option<bool> {
    let node_id = store.layer(layer).node_id()?;
    read_node_data(applier, node_id, |data| {
        translate_leaf_text(store, layer, &data, children)
    })
    .flatten()
}

// Whether `layer` drew its node's text and nothing else.
pub(super) fn draws_text_alone(store: &SceneStore, layer: RecordId) -> bool {
    store.layer(layer).kind() != RecordKind::Wrapper && text_alone(store.items(layer))
}

// Whether `items`, what a node drew, are its text and nothing else.
pub(super) fn text_alone(items: &[Item]) -> bool {
    matches!(items, [item] if item.kind() == ItemKind::Text)
}

// The text `record` drew, when it drew that and nothing else.
pub(super) fn drawn_text(
    store: &mut SceneStore,
    record: RecordId,
) -> Option<&mut TextPrimitiveNode> {
    let [item] = *store.items(record) else {
        return None;
    };
    (item.kind() == ItemKind::Text).then(|| store.text_mut(record, item))
}

#[inline]
fn text_primitive_from_drawn(node_id: NodeId, drawn: DrawnText) -> TextPrimitiveNode {
    let placement = TextPlacement::of(&drawn);
    let font_size = drawn
        .visual_style
        .resolve_font_size(cranpose_ui_graphics::DEFAULT_FONT_SIZE);
    let paint = TextPaintCache::of_text(
        &drawn.visual_style,
        drawn.text.span_styles(),
        (font_size, &drawn.layout),
    );
    TextPrimitiveNode::new(crate::graph::TextPrimitiveSpec {
        node_id,
        rect: placement.rect,
        render_text: drawn.text,
        layout: drawn.layout,
        text_style: drawn.visual_style,
        font_size,
        overflow: placement.overflow,
        clip: placement.clip,
        paint,
    })
}

#[inline]
pub(super) fn add_text_from_parts(
    store: &mut SceneStore,
    parts: &mut TextNodeParts,
) -> Option<Item> {
    add_text_from_drawn(store, parts.node_id, &mut parts.drawn)
}

#[inline(never)]
fn add_text_from_drawn(
    store: &mut SceneStore,
    node_id: NodeId,
    drawn: &mut Option<DrawnText>,
) -> Option<Item> {
    let text = text_primitive_from_drawn(node_id, drawn.take()?);
    Some(store.add_text(text))
}

#[inline(never)]
pub(super) fn add_text_from_slices(
    store: &mut SceneStore,
    node_id: NodeId,
    slices: &SlicesView<'_>,
    size: Size,
) -> Option<Item> {
    let mut drawn = slices.drawn_text(size).filter(|text| text.rect.width > 0.0);
    add_text_from_drawn(store, node_id, &mut drawn)
}

// Writes the text of `parts` into `drawn`, the text its node drew before: a
// style that stays keeps its paint, for the same text and for another without
// spans, as a ticker shows each frame. False, leaving `drawn` as it was, when
// the node draws no text now.
pub(super) fn refresh_text_node(drawn: &mut TextPrimitiveNode, parts: &mut TextNodeParts) -> bool {
    let Some(text) = parts.drawn.take() else {
        return false;
    };
    let same_text = Arc::ptr_eq(&drawn.render_text, &text.text);
    let keeps_paint = drawn.text_style.ptr_eq(&text.visual_style)
        && (same_text
            || (drawn.render_text.span_styles().is_empty() && text.text.span_styles().is_empty()))
        && drawn.paint.suits(&text.layout);
    if !keeps_paint {
        *drawn = text_primitive_from_drawn(parts.node_id, text);
        return true;
    }
    let placement = TextPlacement::of(&text);
    if !same_text {
        drawn.render_text = text.text;
    }
    drawn.rect = placement.rect;
    drawn.set_clip(placement.clip);
    drawn.set_overflow(placement.overflow);
    drawn.layout = text.layout;
    true
}

// Where a node's text draws, and the rectangle that cuts it.
struct TextPlacement {
    rect: Rect,
    clip: Option<Rect>,
    overflow: TextOverflow,
}

impl TextPlacement {
    // Where `text` draws. Inline: every text node places its text each time
    // the scene takes it.
    #[inline]
    fn of(text: &DrawnText) -> Self {
        let text_rect = text.rect;
        let overflow = text.overflow;
        let pan = text
            .pan
            .as_ref()
            .and_then(|resolve| resolve(text_rect.size()));
        let moved = pan.unwrap_or(Point::ZERO);
        // The layout aligns its lines across its own width; it draws from the
        // content's corner.
        let rect = Rect {
            x: text_rect.x - moved.x,
            y: text_rect.y - moved.y,
            width: text.layout.width(),
            height: text.layout.height(),
        };
        let text_bounds = Rect {
            height: text_rect.height.max(0.0),
            ..text_rect
        };
        // As Compose cuts a text at its box only when the layout overflows
        // it, glyph ink past a fitting layout draws; a text that pans cuts.
        let overflows = || {
            rect.width > text_bounds.width
                || rect.height > text_bounds.height
                || text.layout.did_overflow_width()
                || text.layout.did_overflow_height()
        };
        let clip = (pan.is_some() || (overflow != TextOverflow::Visible && overflows()))
            .then(|| pad_clip_rect(text_bounds));
        Self {
            rect,
            clip,
            overflow,
        }
    }
}

fn pad_clip_rect(rect: Rect) -> Rect {
    Rect {
        x: rect.x - TEXT_CLIP_PAD,
        y: rect.y - TEXT_CLIP_PAD,
        width: (rect.width + TEXT_CLIP_PAD * 2.0).max(0.0),
        height: (rect.height + TEXT_CLIP_PAD * 2.0).max(0.0),
    }
}
