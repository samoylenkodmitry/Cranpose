//! A scroll as one move. A translated container whose content a rigid snap
//! carries lies on whole pixels: when only the offset it moves its children
//! by changes, each item of its subtree moves by the whole pixels between the
//! snaps of the anchor the items hold and the anchor now. The update moves
//! the subtree's items in place, in place of pushing every item of the
//! subtree again.

use std::ops::Range;

use cranpose_core::{RecordId, RecordRef};
use cranpose_render_common::scene_store::{ItemKind, LayerRef, SceneStore};
use cranpose_ui_graphics::{Point, Rect};

use super::{Repush, passed_down_by, session};
use crate::{
    frame::Frame,
    pipeline::{
        RasterTraversalContext, layer_raster_mapping, layer_snap_anchors, round_clip::is_round_clip,
    },
    scene::{ImagePlace, RasterScene, SubtreeItems},
    scene_item::ItemRef,
    shift::Shift,
};

// The container of the frame that holds the record at `place`, beneath it.
#[inline]
pub(super) fn frame_above(
    scene: &RasterScene,
    store: &SceneStore,
    place: usize,
) -> Option<RecordId> {
    if scene.frames.is_empty() {
        return None;
    }
    frame_containing(scene, store, place)
}

#[inline(never)]
fn frame_containing(scene: &RasterScene, store: &SceneStore, place: usize) -> Option<RecordId> {
    scene.frames.records().find_map(|frame| {
        let container = scene.route(frame)?;
        let beneath = container < place && place < scene.subtrees[container].end;
        beneath.then(|| store.resolve(frame)).flatten()
    })
}

// Whether the record `id`, whose subtree the scene pushed as `old` says,
// can move as a frame: it pushed as one, it changed only the offset it moves
// its children by, and the store changed no record beneath it, `stamps` being
// the records it changed.
#[inline]
pub(super) fn can_shift(
    scene: &RasterScene,
    store: &SceneStore,
    (old, id): (&SubtreeItems, RecordId),
    stamps: &[RecordRef],
) -> bool {
    store.layer(id).translated_content_context()
        && can_shift_container(scene, store, (old, id), stamps)
}

#[inline(never)]
fn can_shift_container(
    scene: &RasterScene,
    store: &SceneStore,
    (old, id): (&SubtreeItems, RecordId),
    stamps: &[RecordRef],
) -> bool {
    old.passed_down
        .and_then(|at| scene.passed_down.get(at))
        .is_some_and(|passed| passed.framed)
        && store.layer(id).only_translated_since(old.changes)
        && !stamped_beneath(store, stamps, id)
}

// Whether any of `stamps` names a record beneath `container`.
fn stamped_beneath(store: &SceneStore, stamps: &[RecordRef], container: RecordId) -> bool {
    stamps
        .iter()
        .filter_map(|&stamped| store.resolve(stamped))
        .any(|stamped| {
            let mut above = store.parent(stamped);
            while let Some(record) = above {
                if record == container {
                    return true;
                }
                above = store.parent(record);
            }
            false
        })
}

// Where a push of `layer` would put its content's snap, with the transform
// that places it. Out of line: the push walk compiles the two calls inline.
#[inline(never)]
fn pushed_anchor(
    layer: LayerRef<'_>,
    context: &RasterTraversalContext<'_>,
) -> (
    cranpose_render_common::graph::ProjectiveTransform,
    Option<Point>,
) {
    let transform = layer.placement().then(*context.parent_transform);
    let mapping = layer_raster_mapping(layer, layer.graphics_layer(), &transform, context);
    let content_layer = mapping.content_layer();
    let (anchor, _) = layer_snap_anchors(layer, context, &transform, &mapping, &content_layer);
    (transform, anchor)
}

impl Repush<'_> {
    // Moves the items of the subtree of `record`, the container whose record
    // is at `place`, to where its content offset now puts them, in place of
    // pushing them again, and adds the areas that differ. `false`, with
    // nothing changed, when the subtree cannot be a frame: it pushes again.
    #[inline(never)]
    pub(super) fn shift_frame(
        &mut self,
        store: &SceneStore,
        record: RecordId,
        place: usize,
        parent: Option<usize>,
    ) -> bool {
        let layer = store.layer(record);
        let head = self.scene.subtrees[place];
        let Some(passed) = head
            .passed_down
            .and_then(|at| self.scene.passed_down.get(at))
        else {
            return false;
        };
        let Some(pushed) = passed.snap_anchor.filter(|_| passed.framed) else {
            return false;
        };
        let (pushed_transform, clip) = (passed.transform, passed.clip);
        if layer.translated_content_offset() != layer.content_offset() {
            return false;
        }
        let above = parent.and_then(|at| self.scene.passed_down.get(at));
        let inherited = self.inherited(above);
        let context = self.context(above, &inherited);
        let (transform, anchor) = pushed_anchor(layer, &context);
        let Some(anchor) = anchor.filter(|_| transform == pushed_transform) else {
            return false;
        };
        let frame_ref = store.record_ref(record);
        let held = self.scene.frames.position(frame_ref);
        let from = held.map_or(pushed, |position| self.scene.frames.anchor(position));
        let Some((shift, moved)) = Shift::snapping(from, anchor) else {
            return false;
        };
        let position = match held {
            Some(position) => position,
            None if holds_only_content(self.scene, &head, layer, (pushed, clip)) => {
                self.scene.frames.add(Frame {
                    record: frame_ref,
                    anchor: pushed,
                })
            }
            None => return false,
        };
        if !shift.is_none() {
            session(self.rewrite).move_items(self.scene, content_items(&head, layer), shift);
            self.scene.frames.set_anchor(position, moved);
        }
        true
    }

    // Ends the chance of the container above `record` to be a frame, after a
    // push of `record` that passed over a node its clip cut away: a shift
    // would bring that node into view without its items.
    #[cold]
    #[inline(never)]
    pub(super) fn forget_frame_above(&mut self, store: &SceneStore, record: RecordId) {
        let mut above = store.parent(record);
        while let Some(container) = above {
            let entry = passed_down_by(self.scene, store, container);
            if let Some(passed) = entry.and_then(|at| self.scene.passed_down.get_mut(at)) {
                if !passed.translated {
                    return;
                }
                passed.framed = false;
            }
            above = store.parent(container);
        }
    }

    // Forgets the frames whose container lies in the subtree of the record at
    // `place`, which pushes again.
    #[inline(never)]
    pub(super) fn forget_frames_within(&mut self, place: usize) {
        let end = self.scene.subtrees[place].end;
        let mut frames = std::mem::take(&mut self.scene.frames);
        frames.retain(|record| {
            !self
                .scene
                .route(record)
                .is_some_and(|container| place <= container && container < end)
        });
        self.scene.frames = frames;
    }
}

// How many items the round corners of the clip of `layer` take before its
// content, and as many after it.
fn corner_items(layer: LayerRef<'_>) -> usize {
    usize::from(is_round_clip(layer.graphics_layer()))
}

// The places in the order of what the subtree of `layer`, whose record is
// `head`, draws within its own corners, which stay where they are when the
// content moves.
fn content_items(head: &SubtreeItems, layer: LayerRef<'_>) -> Range<usize> {
    let corners = corner_items(layer);
    head.start.order + corners..head.stop.order.saturating_sub(corners)
}

// Whether the items of the subtree whose record is `head`, container
// `layer`, move together as one frame: the container draws nothing of its
// own, and each item takes the snap `anchor` and the `clip` the container
// passed down, so that each lies where the snap of the offset puts it. A
// shadow follows the light and an image that turns goes by its own
// transform.
fn holds_only_content(
    scene: &RasterScene,
    head: &SubtreeItems,
    layer: LayerRef<'_>,
    (anchor, clip): (Point, Option<Rect>),
) -> bool {
    let items = content_items(head, layer);
    let content = head.stop.since(head.start);
    !items.is_empty()
        && content.shadows == 0
        && content.backdrops == corner_items(layer) * 2
        && layer.item_kinds().all(|kind| kind == ItemKind::Child)
        && scene.order[items]
            .iter()
            .all(|&item| follows_snap_and_clip(scene.item(item), anchor, clip))
}

// Whether `item` takes the snap `anchor` and the `clip` and so moves with a
// whole frame of such items: a shadow, whose clip follows the snap, and an
// image placed by a transform do not.
fn follows_snap_and_clip(item: ItemRef<'_>, anchor: Point, clip: Option<Rect>) -> bool {
    let (held_anchor, held_clip) = match item {
        ItemRef::Shape(draw) => (draw.snap_anchor, draw.clip),
        ItemRef::Text(draw) => (draw.snap_anchor, draw.clip),
        ItemRef::Image(draw) if matches!(draw.place, ImagePlace::Flat) => {
            (draw.snap_anchor, draw.clip)
        }
        ItemRef::Image(_) | ItemRef::Shadow(_) | ItemRef::Backdrop(_) => return false,
    };
    held_anchor == Some(anchor) && held_clip == clip
}
