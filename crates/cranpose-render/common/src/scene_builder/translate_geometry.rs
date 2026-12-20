use cranpose_core::{MemoryApplier, NodeId, RecordId, collections::map::HashMap};
use cranpose_ui::{ModifierNodeSlices, Point, Rect};
use cranpose_ui_graphics::GraphicsLayer;

use super::{
    AbsOrigin, Inherited, LowerContext, ParentOrigin, TranslateAncestorContext,
    inline_leaf::retext_kept_inline,
    node_layer::{GeometryPublish, children_window_clip},
    placing_transform, publish_retained_window_geometry, text_node,
    translate_layer::PlacedChild,
};
use crate::{
    NodeUpdate,
    layer_transform::laid_out_transform_to_window,
    scene_store::{LayerRef, RecordKind, SceneStore},
};

#[derive(Clone, Copy, Default)]
pub(super) struct TranslateGeometry {
    pub(super) content_offset: Point,
    // Where the node's children lie in the window; `None` when no node of the
    // update reads it.
    children_abs: Option<AbsOrigin>,
}

// Resolves where a node laid out as `layout_state` lies in the window when
// `parent_abs` is `Some`, publishes window geometry (or pointer input size
// alone) per `publish`, and writes what its children inherit into `target`
// when `Some`.
pub(super) fn publish_node_geometry(
    layout_state: &cranpose_ui::widgets::LayoutState,
    slices: &ModifierNodeSlices,
    graphics_layer: &GraphicsLayer,
    local_bounds: Rect,
    parent_abs: Option<&AbsOrigin>,
    publish: GeometryPublish,
    target: Option<&mut Option<AbsOrigin>>,
) {
    let Some(parent_abs) = parent_abs else {
        if let Some(target) = target {
            *target = None;
        }
        if publish == GeometryPublish::Publish {
            slices.publish_pointer_input_size(layout_state.size());
        }
        return;
    };
    let top_left = Point {
        x: parent_abs.content_origin.x + layout_state.position().x,
        y: parent_abs.content_origin.y + layout_state.position().y,
    };
    let outer_window = slices.outer_transform_to_window(
        parent_abs.window_transform,
        top_left,
        layout_state.size(),
    );
    let window_transform =
        laid_out_transform_to_window(outer_window, top_left, local_bounds, graphics_layer);
    if publish == GeometryPublish::Publish {
        slices.publish_window_geometry(
            top_left,
            window_transform,
            parent_abs.clip,
            layout_state.size(),
        );
    }
    if let Some(target) = target {
        let content_offset = layout_state.content_offset();
        let own_clip = (slices.clip_to_bounds() || graphics_layer.clip).then_some(local_bounds);
        *target = Some(AbsOrigin {
            content_origin: Point {
                x: top_left.x + content_offset.x,
                y: top_left.y + content_offset.y,
            },
            window_transform,
            clip: children_window_clip(parent_abs.clip, own_clip, top_left, window_transform),
        });
    }
}

impl TranslateGeometry {
    // Publishes the node's window geometry and records what its children
    // inherit directly into `self`.
    #[inline]
    pub(super) fn publish_and_store(
        &mut self,
        layout_state: &cranpose_ui::widgets::LayoutState,
        slices: &ModifierNodeSlices,
        graphics_layer: &GraphicsLayer,
        local_bounds: Rect,
        parent_abs: Option<&AbsOrigin>,
    ) {
        self.content_offset = layout_state.content_offset();
        publish_node_geometry(
            layout_state,
            slices,
            graphics_layer,
            local_bounds,
            parent_abs,
            GeometryPublish::Publish,
            Some(&mut self.children_abs),
        );
    }

    // What the children of `container`, the layer laid out here, take from
    // it.
    pub(super) fn children_context<'a>(
        &'a self,
        container: LayerRef<'_>,
    ) -> TranslateAncestorContext<'a> {
        TranslateAncestorContext {
            inherited: Inherited {
                motion_context_animated: container.motion_context_animated(),
                parent_content_offset: self.content_offset,
            },
            parent_abs: self
                .child_abs()
                .map_or(ParentOrigin::Unread, ParentOrigin::Known),
        }
    }

    pub(super) fn child_abs(&self) -> Option<&AbsOrigin> {
        self.children_abs.as_ref()
    }
}

pub(super) fn translate_retained_child(
    store: &mut SceneStore,
    layer: RecordId,
    position: Point,
    content_offset: Point,
) {
    let transform = placing_transform(
        store.layer(layer).local_bounds(),
        position,
        store.graphics_layer(layer),
        content_offset,
    );
    store.set_placement(layer, position, transform);
}

// What a translated container does with the layer of a previous child it
// places.
#[derive(Clone, Copy)]
pub(super) enum KeptChild {
    // The walk beneath the container brings the layer up to date.
    Left,
    // The layer follows the child's placement: the child was not dirty, it
    // only moved, which this step settles, or its layer properties or
    // draws changed, which the walk beneath settles.
    Moved,
    // The child, a label kept for new text or a new size, writes its text
    // into the layer where it now lies.
    Retexted,
}

// Brings a child a translated container keeps to its placement among the
// container's `children`, as `placed.kept` says. A subtree that publishes
// window origins publishes them again from where it now lies. Inline: most
// kept children only move.
#[inline]
pub(super) fn move_kept_child(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    record: RecordId,
    placed: &PlacedChild,
    children: &TranslateAncestorContext<'_>,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) {
    let position = placed.geometry.position;
    match placed.kept {
        KeptChild::Left => {}
        KeptChild::Moved if store.layer(record).kind() == RecordKind::Leaf => {
            store.move_leaf(record, position);
        }
        KeptChild::Moved => move_kept_layer(applier, store, record, position, children),
        KeptChild::Retexted => {
            write_kept_label(applier, store, record, placed, children, dirty_nodes);
        }
    }
}

// Moves `record`, a layer the step keeps, to `position`; a subtree that
// publishes window origins publishes them again from there.
#[inline(never)]
fn move_kept_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    record: RecordId,
    position: Point,
    children: &TranslateAncestorContext<'_>,
) {
    translate_retained_child(
        store,
        record,
        position,
        children.inherited.parent_content_offset,
    );
    if store.layer(record).has_origin_sinks()
        && let Some(parent_abs) = children.parent_abs.resolve(store)
    {
        publish_retained_window_geometry(applier, store.layer(record), parent_abs);
    }
}

// Writes the text of a label the step keeps where it now lies. A label
// whose text cannot be written in place stays dirty for the walk beneath.
#[inline(never)]
fn write_kept_label(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    record: RecordId,
    placed: &PlacedChild,
    children: &TranslateAncestorContext<'_>,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) {
    let written = match store.layer(record).kind() {
        RecordKind::Leaf => {
            let context = LowerContext::beneath(*children, store);
            retext_kept_inline(applier, store, record, context)
        }
        RecordKind::Layer | RecordKind::Wrapper | RecordKind::DrawGroup => {
            text_node::retext_kept_leaf(applier, store, record, *children) == Some(true)
        }
    };
    if written {
        dirty_nodes.remove(&placed.id);
    }
}
