//! Shape runs, images, draw operations, shadows, and layer draw records.

use std::{ops::Range, sync::Arc};

use cranpose_core::NodeId;
use cranpose_render_common::{
    graph::DrawCommandId,
    layer_shadow::ShadowRRect,
    scene_store::{RecordedShapes, SolidFill},
};
use cranpose_ui_graphics::{
    BlendMode, Color, ColorFilter, CommandRecording, GraphicsLayer, ImageBitmap, ImageSampling,
    RecordSegment, Rect, RenderEffect, ShapeRecord, ShapeRecordBody, ShapeRecordCurve,
    ShapeRecorder,
};

use super::{ClipRounding, Placement, SnapAnchor, TextDraw};
use crate::scenes::DrawIndex;

#[derive(Clone, Copy)]
enum RunKey {
    None,
    Print(u64),
    Command(DrawCommandId),
}

const _: () = assert!(size_of::<RunKey>() <= 16, "RunKey stays at most 16 B");

// One recording's shapes drawn under one placement: the POD tables the
// GPU reads, shared with the recorder, and the segment range this run
// covers. `command` keys the retained GPU copy; a run without one (a
// layer's loose primitives, a shadow) is copied into the frame arena.
#[derive(Clone)]
pub(crate) struct RunDraw {
    pub recorder: Arc<ShapeRecorder>,
    key: RunKey,
    pub segments: Range<u32>,
    pub records: u32,
    holds_only_rects: bool,
    pub placement: Placement,
    // The scene-space rect the run's records can reach, before snapping.
    pub bounds: Rect,
}

const _: () = assert!(size_of::<RunDraw>() <= 120, "RunDraw stays at most 120 B");

impl RunDraw {
    #[inline]
    pub(crate) fn print(&self) -> Option<u64> {
        match self.key {
            RunKey::Print(print) => Some(print),
            RunKey::None | RunKey::Command(_) => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn set_command(&mut self, command: Option<DrawCommandId>) {
        self.key = command.map_or(RunKey::None, RunKey::Command);
    }

    #[inline]
    pub(crate) fn command(&self) -> Option<DrawCommandId> {
        match self.key {
            RunKey::Command(command) => Some(command),
            RunKey::None | RunKey::Print(_) => None,
        }
    }

    pub(crate) fn of(
        recording: &CommandRecording,
        command: Option<DrawCommandId>,
        segments: Range<u32>,
        placement: Placement,
    ) -> Self {
        let records = recording.shape_count_in(&segments);
        Self::with_bounds_and_records(
            Arc::clone(recording.shape_recorder()),
            command.map_or(RunKey::None, RunKey::Command),
            segments,
            records,
            recording.shape_bounds(),
            placement,
        )
    }

    // A run of the shapes of a shape item, in the chunk the store shares
    // among its shape items; `None` for an item that draws nothing.
    pub(crate) fn of_recorded(
        print: u64,
        shapes: RecordedShapes<'_>,
        placement: Placement,
    ) -> Self {
        Self::with_bounds_and_records(
            Arc::clone(shapes.recorder),
            RunKey::Print(print),
            shapes.segments,
            shapes.count,
            Some(shapes.coverage),
            placement,
        )
    }

    fn with_bounds_and_records(
        recorder: Arc<ShapeRecorder>,
        key: RunKey,
        segments: Range<u32>,
        records: u32,
        shape_bounds: Option<Rect>,
        placement: Placement,
    ) -> Self {
        let bounds = shape_bounds.map_or(
            Rect {
                x: placement.offset.x,
                y: placement.offset.y,
                width: 0.0,
                height: 0.0,
            },
            |bounds| placement.translated_bounds(bounds),
        );
        const RECTS: u8 = (1 << cranpose_ui_graphics::FRAGMENT_KIND_FILL)
            | (1 << cranpose_ui_graphics::FRAGMENT_KIND_STROKE);
        let holds_only_rects = recorder.tables().segments
            [segments.start as usize..segments.end as usize]
            .iter()
            .filter(|segment| segment.lane == cranpose_ui_graphics::RecordLane::Shapes)
            .all(|segment| segment.kinds & !RECTS == 0);
        Self {
            recorder,
            key,
            segments,
            records,
            holds_only_rects,
            placement,
            bounds,
        }
    }

    // The whole recorder as one run, when it recorded anything.
    pub(crate) fn whole(recorder: Arc<ShapeRecorder>, placement: Placement) -> Option<Self> {
        (!recorder.is_empty()).then(|| {
            let segments = recorder.all_segments();
            let records = recorder.tables().shapes.len() as u32;
            let bounds = recorder.bounds();
            Self::with_bounds_and_records(
                recorder,
                RunKey::None,
                segments,
                records,
                bounds,
                placement,
            )
        })
    }

    pub(crate) fn tables(&self) -> &cranpose_ui_graphics::RecordTables {
        self.recorder.tables()
    }

    pub(crate) fn segment_records(&self) -> impl Iterator<Item = &RecordSegment> {
        self.tables().segments[self.segments.start as usize..self.segments.end as usize]
            .iter()
            .filter(|segment| segment.lane == cranpose_ui_graphics::RecordLane::Shapes)
    }

    pub(crate) fn record_count(&self) -> u32 {
        self.records
    }

    // What the run weighs among others: its records, and each side of a slice
    // of its path fills as one more.
    #[inline]
    pub(crate) fn weight(&self) -> usize {
        let sides = if self.tables().shapes.sides().is_empty() {
            0
        } else {
            self.path_sides()
        };
        self.records as usize + sides
    }

    // Out of the callers' way: few runs hold paths.
    #[inline(never)]
    fn path_sides(&self) -> usize {
        let shapes = &self.tables().shapes;
        self.segment_records()
            .filter(|segment| segment.holds_paths())
            .map(|segment| shapes.sides_of(segment.range()).len())
            .sum()
    }

    // Whether every record of the run is a rect or a rounded rect, filled or
    // stroked: no line, path slice or arc.
    #[inline]
    pub(crate) fn holds_only_rects(&self) -> bool {
        self.holds_only_rects
    }
}

// One compact solid rect or uniform rounded-rect fill drawn under one placement,
// avoiding an `Arc<ShapeRecorder>` allocation and 120 B `RunDraw`.
#[derive(Clone)]
pub(crate) struct SolidFillDraw {
    pub fill: SolidFill,
    pub placement: Placement,
}

const _: () = assert!(
    size_of::<SolidFillDraw>() <= 80,
    "SolidFillDraw stays at most 80 B"
);

impl SolidFillDraw {
    #[inline]
    pub(crate) fn bounds(&self) -> Rect {
        self.placement.translated_bounds(self.fill.rect())
    }

    #[inline]
    pub(crate) fn gpu_shape(&self) -> (ShapeRecordBody, ShapeRecordCurve) {
        ShapeRecorder::solid_background_shape(
            self.fill.rect(),
            self.fill.radii(),
            self.fill.color(),
        )
    }

    #[inline(never)]
    pub(crate) fn gpu_record(&self) -> (ShapeRecordBody, ShapeRecordCurve, RecordSegment) {
        ShapeRecorder::solid_background_record(
            self.fill.rect(),
            self.fill.radii(),
            self.fill.color(),
        )
    }

    #[inline(never)]
    pub(crate) fn occludes(&self) -> bool {
        ShapeRecorder::solid_background_occludes(
            self.fill.width(),
            self.fill.height(),
            self.fill.radii(),
            self.fill.color(),
        )
    }

    #[inline]
    pub(crate) fn shape_record_from(
        body: &ShapeRecordBody,
        curve: &ShapeRecordCurve,
    ) -> ShapeRecord {
        ShapeRecord {
            rect: body.rect,
            radii: curve.radii,
            color: body.color,
            stroke_width: body.stroke_width,
            flags: body.flags,
            brush: 0,
            reserved: 0,
            arc: [0.0; 4],
            arc_band: [0.0; 4],
            arc_normalized: curve.arc_normalized,
        }
    }

    #[inline(never)]
    pub(crate) fn shape_record(&self) -> ShapeRecord {
        let (body, curve) = self.gpu_shape();
        Self::shape_record_from(&body, &curve)
    }
}

#[derive(Clone)]
pub(crate) struct ImageDraw {
    pub rect: Rect,
    pub quad: [[f32; 2]; 4],
    pub snap_anchor: Option<SnapAnchor>,
    pub image: ImageBitmap,
    pub alpha: f32,
    pub color_filter: Option<ColorFilter>,
    pub sampling: ImageSampling,
    pub clip: Option<Rect>,
    // The rounded clip the image takes in place.
    pub rounding: Option<ClipRounding>,
    pub blend_mode: BlendMode,
    pub src_rect: Option<Rect>,
    pub motion_context_animated: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum DrawOpKind {
    Run(DrawIndex),
    Image(DrawIndex),
    Text(DrawIndex),
    Shadow(DrawIndex),
    RRectShadow(DrawIndex),
    RetainedChunk(DrawIndex),
    SolidFill(DrawIndex),
}

impl DrawOpKind {
    pub(crate) fn is_image_or_shadow(self) -> bool {
        matches!(
            self,
            Self::Image(_) | Self::Shadow(_) | Self::RRectShadow(_)
        )
    }
}

const DRAW_OP_INDEX_BITS: u32 = 29;
const DRAW_OP_INDEX_MASK: u32 = (1 << DRAW_OP_INDEX_BITS) - 1;
pub(crate) const DRAW_OP_TAG_RUN: u32 = 0;
pub(crate) const DRAW_OP_TAG_IMAGE: u32 = 1;
pub(crate) const DRAW_OP_TAG_TEXT: u32 = 2;
pub(crate) const DRAW_OP_TAG_SHADOW: u32 = 3;
pub(crate) const DRAW_OP_TAG_RRECT_SHADOW: u32 = 4;
pub(crate) const DRAW_OP_TAG_RETAINED_CHUNK: u32 = 5;
pub(crate) const DRAW_OP_TAG_SOLID_FILL: u32 = 6;

#[cold]
#[inline(never)]
fn draw_op_overflow() -> ! {
    panic!("draw op z_index or index overflowed packed representation");
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct DrawOp {
    z_index: u32,
    packed_kind: u32,
}

const _: () = assert!(size_of::<DrawOp>() == 8, "DrawOp stays 8 B");

impl DrawOp {
    #[inline]
    pub(crate) fn from_parts(z_index: usize, tag: u32, index: usize) -> Self {
        let Ok(z_index) = u32::try_from(z_index) else {
            draw_op_overflow();
        };
        let Ok(index) = u32::try_from(index) else {
            draw_op_overflow();
        };
        if index > DRAW_OP_INDEX_MASK {
            draw_op_overflow();
        }
        Self {
            z_index,
            packed_kind: (tag << DRAW_OP_INDEX_BITS) | index,
        }
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn new(z_index: usize, kind: DrawOpKind) -> Self {
        let (tag, index) = match kind {
            DrawOpKind::Run(i) => (DRAW_OP_TAG_RUN, i.raw() as usize),
            DrawOpKind::Image(i) => (DRAW_OP_TAG_IMAGE, i.raw() as usize),
            DrawOpKind::Text(i) => (DRAW_OP_TAG_TEXT, i.raw() as usize),
            DrawOpKind::Shadow(i) => (DRAW_OP_TAG_SHADOW, i.raw() as usize),
            DrawOpKind::RRectShadow(i) => (DRAW_OP_TAG_RRECT_SHADOW, i.raw() as usize),
            DrawOpKind::RetainedChunk(i) => (DRAW_OP_TAG_RETAINED_CHUNK, i.raw() as usize),
            DrawOpKind::SolidFill(i) => (DRAW_OP_TAG_SOLID_FILL, i.raw() as usize),
        };
        Self::from_parts(z_index, tag, index)
    }

    #[inline]
    pub(crate) const fn z_index(self) -> usize {
        self.z_index as usize
    }

    #[inline]
    pub(crate) const fn kind(self) -> DrawOpKind {
        let index = DrawIndex::from_raw(self.packed_kind & DRAW_OP_INDEX_MASK);
        match self.packed_kind >> DRAW_OP_INDEX_BITS {
            DRAW_OP_TAG_RUN => DrawOpKind::Run(index),
            DRAW_OP_TAG_IMAGE => DrawOpKind::Image(index),
            DRAW_OP_TAG_TEXT => DrawOpKind::Text(index),
            DRAW_OP_TAG_SHADOW => DrawOpKind::Shadow(index),
            DRAW_OP_TAG_RRECT_SHADOW => DrawOpKind::RRectShadow(index),
            DRAW_OP_TAG_RETAINED_CHUNK => DrawOpKind::RetainedChunk(index),
            _ => DrawOpKind::SolidFill(index),
        }
    }
}

// Who draws a blurred shadow frame after frame: the renderer keeps one
// surface for each, which a changed shadow blurs into again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShadowOwner {
    // The shadow of a text node's glyphs.
    Text(NodeId),
    // The shadow a draw command records as the primitive at this index among
    // those it records outside its shapes.
    Command(DrawCommandId, u32),
}

/// A shadow's casters: the shapes as one run in the shadow's own space,
/// the cutouts taken after the blur as another under the same placement,
/// and the texts. The shapes' blend modes ride in the records.
#[derive(Clone)]
pub(crate) struct ShadowDraw {
    pub owner: Option<ShadowOwner>,
    pub shapes: Option<RunDraw>,
    pub post_blur_cutouts: Option<RunDraw>,
    pub texts: Vec<TextDraw>,
    pub blur_radius: f32,
    pub clip: Option<Rect>,
    // What the blurred casters show within: an inner shadow's own box.
    pub rounded_clip: Option<LayerRoundedClip>,
    pub z_index: usize,
}

impl ShadowDraw {
    pub(crate) fn requires_surface(&self) -> bool {
        self.blur_radius > 0.0
            || self.post_blur_cutouts.is_some()
            || self.shapes.as_ref().is_some_and(|shapes| {
                shapes
                    .segment_records()
                    .any(|segment| segment.blend == BlendMode::DstOut)
            })
    }
}

/// One pass of a layer's elevation shadow, drawn straight into the pass:
/// Skia's round rect shadow in the scene's logical space, its color, the
/// clip it is cut to and the rigid anchor it snaps with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RRectShadowDraw {
    pub shadow: ShadowRRect,
    pub color: Color,
    pub clip: Option<Rect>,
    pub snap_anchor: Option<SnapAnchor>,
}

#[derive(Clone)]
pub(crate) struct EffectLayer {
    pub rect: Rect,
    pub clip: Option<Rect>,
    pub snap_anchor: Option<SnapAnchor>,
    pub effect: Option<RenderEffect>,
    pub blend_mode: BlendMode,
    pub composite_alpha: f32,
    pub z_start: usize,
    pub z_end: usize,
}

/// A rounded clip in a scene's logical space, applied as a mask when the
/// clipped content is composited from a texture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LayerRoundedClip {
    pub(crate) rect: Rect,
    pub(crate) radii: [f32; 4],
}

#[derive(Clone)]
pub(crate) struct BackdropLayer {
    pub node_id: Option<NodeId>,
    pub alpha: f32,
    pub rect: Rect,
    /// What the layer paints within: the clips above it and its own.
    pub clip: Option<Rect>,
    /// What its effect may read: the clip the layer is drawn in, the way a
    /// list's edge bounds what lies beneath a control inside it. The layer's
    /// own clip bounds its paint alone, so a control still reads past its
    /// own edge.
    pub reach: Option<Rect>,
    pub rounded_clip: Option<LayerRoundedClip>,
    pub snap_anchor: Option<SnapAnchor>,
    pub effect: RenderEffect,
    pub z_index: usize,
}

/// Where a layer's own primitives land: the layer's bounds and local
/// graphics layer, the clip and anchor they inherit, and whether their
/// motion context animates.
#[derive(Clone, Copy)]
pub(crate) struct ContentContext<'a> {
    pub(crate) layer_bounds: Rect,
    pub(crate) local_layer: &'a GraphicsLayer,
    pub(crate) visual_clip: Option<Rect>,
    pub(crate) rounding: Option<ClipRounding>,
    pub(crate) anchor: Option<SnapAnchor>,
    pub(crate) motion_context_animated: bool,
}

// Comparator passed to `is_sorted_by_key` / `ensure_sorted_by_key` (`FnMut(&DrawOp) -> usize`).
#[allow(
    clippy::trivially_copy_pass_by_ref,
    reason = "FnMut(&DrawOp) -> usize comparator for slice sorting; fires on 64-bit pedantic clippy only"
)]
#[inline]
pub(crate) fn draw_op_z(op: &DrawOp) -> usize {
    op.z_index()
}
