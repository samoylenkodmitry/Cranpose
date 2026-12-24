// Which content snaps to the pixel grid as one rigid block, and where.

use cranpose_render_common::scene_store::{LayerRef, RecordKind};
use cranpose_ui_graphics::{Point, Rect};

use super::direct_translation;
use crate::scene::SnapAnchor;

// The anchor that content under `bounds` snaps to as one block. Content lies in
// its layer's own space: the layer's transform is the compositor's work, and
// moves the anchor with what it drew.
pub(super) fn rigid_snap_anchor(bounds: Rect) -> SnapAnchor {
    SnapAnchor::rigid(Point::new(bounds.x, bounds.y))
}

pub(super) fn layer_has_pixel_sensitive_subtree(layer: LayerRef<'_>) -> bool {
    layer.own_draw_facts().pixel_sensitive
        || layer.has_pixel_sensitive_owned_leaf()
        || layer.children().any(child_is_pixel_sensitive)
}

// Whether `child` draws text or an image its parent moves with it: a leaf,
// or a layer placed by a translation alone.
fn child_is_pixel_sensitive(child: LayerRef<'_>) -> bool {
    match child.kind() {
        RecordKind::Leaf => child.own_draw_facts().pixel_sensitive,
        RecordKind::Layer | RecordKind::Wrapper | RecordKind::DrawGroup => {
            direct_translation(child.transform_to_parent()).is_some()
                && layer_has_pixel_sensitive_subtree(child)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ContentMotion {
    Still,
    Translated,
}

impl From<bool> for ContentMotion {
    fn from(translated: bool) -> Self {
        if translated {
            Self::Translated
        } else {
            Self::Still
        }
    }
}

pub(super) fn content_needs_rigid_snap(layer: LayerRef<'_>, motion: ContentMotion) -> bool {
    let facts = layer.own_draw_facts();
    facts.pixel_sensitive || (motion == ContentMotion::Translated && facts.drawn)
}

// The anchor a layer that starts moving its content as one translated
// block, outside any such block, snaps that content to; `None` for any
// other layer.
pub(super) fn boundary_anchor(
    layer: LayerRef<'_>,
    motion: ContentMotion,
    layer_bounds: Rect,
) -> Option<SnapAnchor> {
    if motion == ContentMotion::Translated || !layer.translated_content_context() {
        return None;
    }
    let offset = layer.translated_content_offset();
    Some(rigid_snap_anchor(
        layer_bounds.translate(offset.x, offset.y),
    ))
}
