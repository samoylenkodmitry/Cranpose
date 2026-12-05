//! Scene structures for GPU rendering

use std::{
    hash::{Hash, Hasher},
    ops::Range,
    sync::Arc,
};

use cranpose_core::{NodeId, collections::growth_slack::GrowthSlack};
pub use cranpose_render_common::graph_scene::{HitRegion, Scene};
use cranpose_render_common::{
    glyph_reach::{InkSpread, glyph_part},
    graph::DrawCommandId,
    layer_paint::LayerPaint,
    layer_shadow::ShadowRRect,
    scene_store::ShapeRef,
    text_paint::TextPaint,
    text_raster::TextRasterRequest,
};
use cranpose_ui::{TextStyle, text::RenderString};
use cranpose_ui_graphics::{
    BlendMode, Color, ColorFilter, CommandRecording, DrawPrimitive, GraphicsLayer, ImageBitmap,
    ImageSampling, Point, Recorded, Rect, RenderEffect, RenderHash, ShapeRecorder,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SnapAnchor {
    pub origin: Point,
    pub device_pixel_step: f32,
}

impl SnapAnchor {
    pub(crate) fn rigid(origin: Point) -> Self {
        Self {
            origin,
            device_pixel_step: 1.0,
        }
    }
}

/// The rounded rect of a clip that records drawn in place take coverage
/// from, as a layer clipped to it composites through the same mask: whole,
/// in logical units, even where a rect clip above cuts into it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ClipRounding {
    pub rect: Rect,
    pub radius: f32,
}

/// Edges this close count as one: a clip met through other sums lands a few
/// ulps away from the rect it bounds.
const CLIP_HOLD_SLACK: f32 = 1e-3;

/// Whether `outer` holds `inner` whole, its edges taken within
/// [`CLIP_HOLD_SLACK`].
pub(crate) fn clip_holds(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x - CLIP_HOLD_SLACK
        && inner.y >= outer.y - CLIP_HOLD_SLACK
        && inner.x + inner.width <= outer.x + outer.width + CLIP_HOLD_SLACK
        && inner.y + inner.height <= outer.y + outer.height + CLIP_HOLD_SLACK
}

// The bits of a placement's data that the shape shader reads; shape.wgsl
// declares the same.
pub(crate) const PLACEMENT_CANONICALIZE: u32 = 1;
pub(crate) const PLACEMENT_CLIPPED: u32 = 2;
pub(crate) const PLACEMENT_FILTERED: u32 = 4;
pub(crate) const PLACEMENT_PAINTED: u32 = 8;
pub(crate) const PLACEMENT_TURNED: u32 = 16;
const PLACEMENT_ROUNDING_CUT: u32 = 32;

/// Where a recording's record space lands in the scene: the logical
/// offset of its origin, the rigid anchor it snaps with, the clip its
/// records take, and the paint every record takes on the way to the
/// device. One placement per run; the vertex stage reads it as a uniform.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Placement {
    pub offset: Point,
    pub snap_anchor: Option<SnapAnchor>,
    /// The rect nothing outside of is drawn; within a rounding, the part
    /// of its rect that the clips above leave.
    pub clip: Option<Rect>,
    pub rounding: Option<ClipRounding>,
    pub alpha: f32,
    /// Boxed: few layers filter, and inline a filter takes 24 bytes of
    /// every placement against 8.
    pub color_filter: Option<Arc<ColorFilter>>,
}

impl Placement {
    /// Whether the placement paints its records: an alpha or a colour
    /// filter, which may leave an opaque colour translucent.
    pub(crate) fn paints(&self) -> bool {
        self.alpha != 1.0 || self.color_filter.is_some()
    }

    pub(crate) fn at(offset: Point, snap_anchor: Option<SnapAnchor>, clip: Option<Rect>) -> Self {
        Self {
            offset,
            snap_anchor,
            clip,
            rounding: None,
            alpha: 1.0,
            color_filter: None,
        }
    }

    /// The placement whose records take the coverage of `rounding`.
    pub(crate) fn with_rounding(self, rounding: Option<ClipRounding>) -> Self {
        Self { rounding, ..self }
    }

    /// Whether the clip has rounded corners the records take coverage from.
    pub(crate) fn clip_rounded(&self) -> bool {
        self.clip.is_some() && self.rounding.is_some()
    }

    /// Whether a rect clip above cuts into the rounding: only the draw's
    /// scissor, which a draw under a turn has none of, cuts its records.
    pub(crate) fn rounding_cut(&self) -> bool {
        self.rounding.is_some_and(|rounding| {
            self.clip
                .is_none_or(|clip| !clip_holds(clip, rounding.rect))
        })
    }

    /// The clip in device pixels at `root_scale` as x, y, width and height:
    /// snapped to the device grid when the placement is.
    pub(crate) fn device_clip(&self, root_scale: f32) -> Option<[f32; 4]> {
        self.clip.map(|clip| self.device_rect(clip, root_scale))
    }

    /// The rect the placement's records test in device pixels: a rounded
    /// clip's whole rect, from which the draw's scissor cuts what the clips
    /// above leave, else the clip.
    pub(crate) fn tested_device_clip(&self, root_scale: f32) -> Option<[f32; 4]> {
        let rounding = self.rounding.filter(|_| self.clip_rounded());
        rounding
            .map(|rounding| rounding.rect)
            .or(self.clip)
            .map(|clip| self.device_rect(clip, root_scale))
    }

    /// `rect` in device pixels at `root_scale` as x, y, width and height:
    /// snapped to the device grid when the placement is.
    pub(crate) fn device_rect(&self, rect: Rect, root_scale: f32) -> [f32; 4] {
        let device = crate::geometry::device_rect(rect, root_scale, self.snap_anchor.is_some());
        [device.x, device.y, device.width, device.height]
    }

    pub(crate) fn data_flags(&self) -> u32 {
        let mut flags = 0;
        if self.snap_anchor.is_some() {
            flags |= PLACEMENT_CANONICALIZE;
        }
        if self.paints() {
            flags |= PLACEMENT_PAINTED;
        }
        // A rounded clip's records test its whole rect, and the clips above
        // cut it by the paint's scissor alone, which interiors draw without.
        if self.clip_rounded() && self.rounding_cut() {
            flags |= PLACEMENT_ROUNDING_CUT;
        }
        flags
    }

    /// A placement that paints its records with the layer's alpha and
    /// colour filter; the layer's affine part is identity for anything
    /// drawn direct.
    pub(crate) fn painted(
        offset: Point,
        snap_anchor: Option<SnapAnchor>,
        clip: Option<Rect>,
        layer: &GraphicsLayer,
    ) -> Self {
        Self {
            offset,
            snap_anchor,
            clip,
            rounding: None,
            alpha: layer.alpha.clamp(0.0, 1.0),
            color_filter: layer
                .color_filter
                .as_ref()
                .map(|filter| Arc::new(filter.clone())),
        }
    }

    pub(crate) fn translated_bounds(&self, local: Rect) -> Rect {
        local.translate(self.offset.x, self.offset.y)
    }
}

/// One recording's shapes drawn under one placement: the POD tables the
/// GPU reads, shared with the recorder, and the segment range this run
/// covers. `command` keys the retained GPU copy; a run without one (a
/// layer's loose primitives, a shadow) is copied into the frame arena.
#[derive(Clone)]
pub(crate) struct RunDraw {
    pub recorder: Arc<ShapeRecorder>,
    /// A hash of the run's own records, for a run of a recorder that holds
    /// other items' records too: the recorder's fingerprint changes with
    /// theirs. `None` keys the run by the fingerprint and its segments.
    pub print: Option<u64>,
    pub command: Option<DrawCommandId>,
    pub segments: Range<u32>,
    pub records: u32,
    pub placement: Placement,
    /// The scene-space rect the run's records can reach, before snapping.
    pub bounds: Rect,
}

impl RunDraw {
    pub(crate) fn of(
        recording: &CommandRecording,
        command: Option<DrawCommandId>,
        segments: Range<u32>,
        placement: Placement,
    ) -> Self {
        let records = recording.shape_count_in(&segments);
        Self::with_bounds_and_records(
            Arc::clone(recording.shape_recorder()),
            command,
            segments,
            records,
            recording.shape_bounds(),
            placement,
        )
    }

    // A run of the shapes of a shape item, in the chunk the store shares
    // among its shape items.
    pub(crate) fn of_shapes(shape: ShapeRef<'_>, placement: Placement) -> Self {
        Self {
            print: Some(shape.print()),
            ..Self::with_bounds_and_records(
                Arc::clone(shape.recorder()),
                None,
                shape.segments(),
                shape.shape_count(),
                shape.coverage(),
                placement,
            )
        }
    }

    fn with_bounds_and_records(
        recorder: Arc<ShapeRecorder>,
        command: Option<DrawCommandId>,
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
        Self {
            recorder,
            print: None,
            command,
            segments,
            records,
            placement,
            bounds,
        }
    }

    /// The whole recorder as one run, when it recorded anything.
    pub(crate) fn whole(recorder: Arc<ShapeRecorder>, placement: Placement) -> Option<Self> {
        (!recorder.is_empty()).then(|| {
            let segments = recorder.all_segments();
            let records = recorder.tables().shapes.len() as u32;
            let bounds = recorder.bounds();
            Self::with_bounds_and_records(recorder, None, segments, records, bounds, placement)
        })
    }

    pub(crate) fn tables(&self) -> &cranpose_ui_graphics::RecordTables {
        self.recorder.tables()
    }

    pub(crate) fn segment_records(
        &self,
    ) -> impl Iterator<Item = &cranpose_ui_graphics::RecordSegment> {
        self.tables().segments[self.segments.start as usize..self.segments.end as usize]
            .iter()
            .filter(|segment| segment.lane == cranpose_ui_graphics::RecordLane::Shapes)
    }

    pub(crate) fn record_count(&self) -> u32 {
        self.records
    }

    // Whether every record of the run is a rect or a rounded rect, filled or
    // stroked: no line, path slice or arc.
    pub(crate) fn holds_only_rects(&self) -> bool {
        const RECTS: u8 = (1 << cranpose_ui_graphics::FRAGMENT_KIND_FILL)
            | (1 << cranpose_ui_graphics::FRAGMENT_KIND_STROKE);
        self.segment_records()
            .all(|segment| segment.kinds & !RECTS == 0)
    }
}

/// The primitives a layer pushes one by one, recorded together under the
/// placement they share until one arrives under another placement or
/// something else takes a z between them.
struct LooseRun {
    recorder: ShapeRecorder,
    placement: Placement,
}

/// A text's string as its draws carry it, with what drawing a cached glyph
/// run reads of it and of its style on every frame: the present thread then
/// loads neither for a text whose run it holds.
#[derive(Clone)]
pub(crate) struct DrawnText {
    string: Arc<RenderString>,
    hash: u64,
    empty: bool,
    gradient: bool,
    static_motion: bool,
    spread: InkSpread,
}

impl DrawnText {
    // `string` drawn in `style`, laid out as `layout`.
    pub(crate) fn of_laid_out(
        string: Arc<RenderString>,
        style: &TextStyle,
        layout: &cranpose_text::TextLayout,
    ) -> Self {
        let spread = InkSpread::of_text(style, string.span_styles(), layout);
        Self::of(string, style, spread)
    }

    /// `string` drawn in `style`, its glyphs' ink spread by `spread`.
    pub(crate) fn of(string: Arc<RenderString>, style: &TextStyle, spread: InkSpread) -> Self {
        let paints_gradient = |span: &cranpose_ui::text::SpanStyle| {
            span.brush
                .as_ref()
                .is_some_and(|brush| !matches!(brush, cranpose_ui_graphics::Brush::Solid(_)))
        };
        let gradient = paints_gradient(&style.span_style)
            || string
                .span_styles()
                .iter()
                .any(|span| paints_gradient(&span.item));
        Self {
            hash: string.render_hash(),
            empty: string.is_empty(),
            gradient,
            static_motion: style
                .paragraph_style
                .text_motion
                .unwrap_or(cranpose_ui::text::TextMotion::Static)
                == cranpose_ui::text::TextMotion::Static,
            spread,
            string,
        }
    }

    /// The string of a plain text (see [`TextPaint::plain`]), its facts
    /// taken from the paint its node worked out: a plain text paints no
    /// gradient, in its style or in a span.
    pub(crate) fn plain(string: Arc<RenderString>, paint: &TextPaint) -> Self {
        Self {
            hash: string.render_hash(),
            empty: string.is_empty(),
            string,
            gradient: false,
            static_motion: paint.static_motion,
            spread: paint.spread,
        }
    }

    pub(crate) fn string(&self) -> &Arc<RenderString> {
        &self.string
    }

    /// [`RenderString::render_hash`] of the string.
    pub(crate) fn render_hash(&self) -> u64 {
        self.hash
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.empty
    }

    /// Whether the style or a span of the string paints with a gradient
    /// brush.
    pub(crate) fn gradient(&self) -> bool {
        self.gradient
    }

    /// Whether the style's motion is static, so its glyphs stay on whole
    /// pixels.
    pub(crate) fn static_motion(&self) -> bool {
        self.static_motion
    }
}

#[derive(Clone)]
pub(crate) struct TextDraw {
    pub node_id: NodeId,
    pub rect: Rect,
    pub snap_anchor: Option<SnapAnchor>,
    pub text: DrawnText,
    /// The lines and glyphs, from `rect`'s top left corner.
    pub layout: cranpose_text::TextLayout,
    // The color of glyphs whose style names none, before `layer_paint`.
    pub color: Color,
    // The paint of the layer over every resolved color of the glyphs;
    // `LayerPaint::NONE` for a draw with colors painted by the pipeline.
    pub layer_paint: LayerPaint,
    pub text_style: Arc<TextStyle>,
    /// `text_style`'s [`TextStyle::render_hash`], hashed once per text.
    pub style_hash: u64,
    pub font_size: f32,
    pub scale: f32,
    pub clip: Option<Rect>,
}

impl TextDraw {
    // The text laid out in `rect` at `scale` device pixels per logical pixel.
    pub(crate) fn raster_request(&self, rect: Rect, scale: f32) -> TextRasterRequest<'_> {
        TextRasterRequest::new(
            &self.layout,
            self.text.string().as_ref(),
            rect,
            &self.text_style,
            self.color,
            scale,
        )
        .with_layer_paint(&self.layer_paint)
    }

    // Hashes the colors of the glyphs: `color` and the paint over it.
    pub(crate) fn hash_glyph_paint<H: Hasher>(&self, state: &mut H) {
        self.color.render_hash().hash(state);
        self.layer_paint.hash(state);
    }

    // The part of `rect`, where the text draws from its top left corner at
    // `scale` units of `rect` a layout pixel, in which its glyphs and their
    // shadows draw.
    pub(crate) fn glyph_reach(&self, rect: Rect, scale: f32) -> Rect {
        glyph_part(rect, &self.layout, scale, self.text.spread)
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
    /// The rounded clip the image takes in place.
    pub rounding: Option<ClipRounding>,
    pub blend_mode: BlendMode,
    pub src_rect: Option<Rect>,
    pub motion_context_animated: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum DrawOpKind {
    Run(usize),
    Image(usize),
    Text(usize),
    Shadow(usize),
    RRectShadow(usize),
    RetainedChunk(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DrawOp {
    pub z_index: usize,
    pub kind: DrawOpKind,
}

/// A shadow's casters: the shapes as one run in the shadow's own space,
/// the cutouts taken after the blur as another under the same placement,
/// and the texts. The shapes' blend modes ride in the records.
#[derive(Clone)]
pub(crate) struct ShadowDraw {
    pub shapes: Option<RunDraw>,
    pub post_blur_cutouts: Option<RunDraw>,
    pub texts: Vec<TextDraw>,
    pub blur_radius: f32,
    pub clip: Option<Rect>,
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

pub(crate) struct CompositorScene {
    pub runs: Vec<RunDraw>,
    loose: LooseRun,
    pub images: Vec<ImageDraw>,
    pub texts: Vec<TextDraw>,
    pub shadow_draws: Vec<ShadowDraw>,
    shadow_recorders: Vec<Arc<ShapeRecorder>>,
    pub rrect_shadows: Vec<RRectShadowDraw>,
    pub draw_ops: Vec<DrawOp>,
    pub retained_chunks: Vec<crate::retained_pass::RetainedChunkRef>,
    pub retained_spans: Vec<crate::retained_pass::RetainedSpan>,
    pub effect_layers: Vec<EffectLayer>,
    pub backdrop_layers: Vec<BackdropLayer>,
    pub next_z: usize,
    // The frames in a row whose draws took less than a quarter of the
    // lists' room.
    roomy_frames: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SceneCapacityHint {
    pub runs: usize,
    pub images: usize,
    pub texts: usize,
    pub shadow_draws: usize,
    pub rrect_shadows: usize,
    pub draw_ops: usize,
    pub effect_layers: usize,
    pub backdrop_layers: usize,
}

const SCENE_BUFFER_POOL_LIMIT: usize = 4;
const ROOMY_FRAMES: u8 = 8;
const ROOM_KEPT: usize = 64 * 1024;

pub(crate) struct SceneBuffers {
    runs: Vec<RunDraw>,
    loose: ShapeRecorder,
    images: Vec<ImageDraw>,
    texts: Vec<TextDraw>,
    shadow_draws: Vec<ShadowDraw>,
    shadow_recorders: Vec<Arc<ShapeRecorder>>,
    rrect_shadows: Vec<RRectShadowDraw>,
    draw_ops: Vec<DrawOp>,
    retained_chunks: Vec<crate::retained_pass::RetainedChunkRef>,
    retained_spans: Vec<crate::retained_pass::RetainedSpan>,
    effect_layers: Vec<EffectLayer>,
    backdrop_layers: Vec<BackdropLayer>,
}

// Gives back the room a burst of draws took in the lists the dropped scenes
// of the thread left for the next.
pub(crate) fn trim_scene_buffer_pool() {
    crate::thread_state::with(|state| {
        for buffers in state.scene_buffer_pool.borrow_mut().iter_mut() {
            buffers.trim();
        }
    });
}

impl SceneBuffers {
    fn trim(&mut self) {
        self.runs.trim_growth_slack();
        self.images.trim_growth_slack();
        self.texts.trim_growth_slack();
        self.shadow_draws.trim_growth_slack();
        self.shadow_recorders.clear();
        self.shadow_recorders.trim_growth_slack();
        self.rrect_shadows.trim_growth_slack();
        self.draw_ops.trim_growth_slack();
        self.retained_chunks.trim_growth_slack();
        self.retained_spans.trim_growth_slack();
        self.effect_layers.trim_growth_slack();
        self.backdrop_layers.trim_growth_slack();
    }
}

impl Drop for CompositorScene {
    fn drop(&mut self) {
        crate::thread_state::try_with(|state| {
            let Ok(mut pool) = state.scene_buffer_pool.try_borrow_mut() else {
                return;
            };
            if pool.len() >= SCENE_BUFFER_POOL_LIMIT {
                pool.remove(0);
            }
            // The next scene takes the room recent frames took, not the room
            // of the largest frame the lists ever held.
            if self.roomy() {
                self.give_back_room();
            }
            self.clear();
            pool.push(SceneBuffers {
                runs: std::mem::take(&mut self.runs),
                loose: std::mem::take(&mut self.loose.recorder),
                images: std::mem::take(&mut self.images),
                texts: std::mem::take(&mut self.texts),
                shadow_draws: std::mem::take(&mut self.shadow_draws),
                shadow_recorders: std::mem::take(&mut self.shadow_recorders),
                rrect_shadows: std::mem::take(&mut self.rrect_shadows),
                draw_ops: std::mem::take(&mut self.draw_ops),
                retained_chunks: std::mem::take(&mut self.retained_chunks),
                retained_spans: std::mem::take(&mut self.retained_spans),
                effect_layers: std::mem::take(&mut self.effect_layers),
                backdrop_layers: std::mem::take(&mut self.backdrop_layers),
            });
        });
    }
}

impl CompositorScene {
    pub(crate) fn new() -> Self {
        Self::with_capacity(SceneCapacityHint::default())
    }

    pub(crate) fn with_capacity(hint: SceneCapacityHint) -> Self {
        if let Some(buffers) =
            crate::thread_state::with(|state| state.scene_buffer_pool.borrow_mut().pop())
        {
            return Self {
                runs: buffers.runs,
                loose: LooseRun {
                    recorder: buffers.loose,
                    placement: Placement::at(Point::default(), None, None),
                },
                images: buffers.images,
                texts: buffers.texts,
                shadow_draws: buffers.shadow_draws,
                shadow_recorders: buffers.shadow_recorders,
                rrect_shadows: buffers.rrect_shadows,
                draw_ops: buffers.draw_ops,
                retained_chunks: buffers.retained_chunks,
                retained_spans: buffers.retained_spans,
                effect_layers: buffers.effect_layers,
                backdrop_layers: buffers.backdrop_layers,
                next_z: 0,
                roomy_frames: 0,
            };
        }
        Self {
            runs: Vec::with_capacity(hint.runs),
            loose: LooseRun {
                recorder: ShapeRecorder::default(),
                placement: Placement::at(Point::default(), None, None),
            },
            images: Vec::with_capacity(hint.images),
            texts: Vec::with_capacity(hint.texts),
            shadow_draws: Vec::with_capacity(hint.shadow_draws),
            shadow_recorders: Vec::new(),
            rrect_shadows: Vec::with_capacity(hint.rrect_shadows),
            draw_ops: Vec::with_capacity(hint.draw_ops),
            retained_chunks: Vec::new(),
            retained_spans: Vec::new(),
            effect_layers: Vec::with_capacity(hint.effect_layers),
            backdrop_layers: Vec::with_capacity(hint.backdrop_layers),
            next_z: 0,
            roomy_frames: 0,
        }
    }

    pub(crate) fn capacity_hint(&self) -> SceneCapacityHint {
        SceneCapacityHint {
            runs: self.runs.len(),
            images: self.images.len(),
            texts: self.texts.len(),
            shadow_draws: self.shadow_draws.len(),
            rrect_shadows: self.rrect_shadows.len(),
            draw_ops: self.draw_ops.len(),
            effect_layers: self.effect_layers.len(),
            backdrop_layers: self.backdrop_layers.len(),
        }
    }

    // Gives back the room a burst of draws left in the lists, once eight
    // frames in a row drew into less than a quarter of it: a scene kept
    // while frames go on, which no rest trims, would hold for good the room
    // of the largest frame it ever carried. Called with the frame's draws
    // still in the lists.
    pub(crate) fn settle_room(&mut self) {
        if !self.roomy() {
            self.roomy_frames = 0;
            return;
        }
        self.roomy_frames += 1;
        if self.roomy_frames < ROOMY_FRAMES {
            return;
        }
        self.roomy_frames = 0;
        self.give_back_room();
    }

    // Gives back the room past the lists' draws, past an eighth of them.
    fn give_back_room(&mut self) {
        self.runs.trim_growth_slack();
        self.images.trim_growth_slack();
        self.texts.trim_growth_slack();
        self.shadow_draws.trim_growth_slack();
        self.rrect_shadows.trim_growth_slack();
        self.draw_ops.trim_growth_slack();
        self.retained_chunks.trim_growth_slack();
        self.retained_spans.trim_growth_slack();
        self.effect_layers.trim_growth_slack();
        self.backdrop_layers.trim_growth_slack();
    }

    // Whether the lists keep more than four times the room the frame's
    // draws take, and more than `ROOM_KEPT`.
    fn roomy(&self) -> bool {
        let (used, kept) = self.room();
        kept > ROOM_KEPT && kept > used.saturating_mul(4)
    }

    // The bytes the lists' draws take, and the bytes of room they keep.
    fn room(&self) -> (usize, usize) {
        fn bytes<T>(list: &Vec<T>) -> (usize, usize) {
            let size = size_of::<T>();
            (list.len() * size, list.capacity() * size)
        }
        [
            bytes(&self.runs),
            bytes(&self.images),
            bytes(&self.texts),
            bytes(&self.shadow_draws),
            bytes(&self.rrect_shadows),
            bytes(&self.draw_ops),
            bytes(&self.effect_layers),
            bytes(&self.backdrop_layers),
        ]
        .into_iter()
        .fold((0, 0), |(used, kept), (u, k)| (used + u, kept + k))
    }

    pub(crate) fn clear(&mut self) {
        self.runs.clear();
        self.loose.recorder.clear();
        self.images.clear();
        self.texts.clear();
        let recorder_limit = self.shadow_draws.capacity().saturating_mul(2);
        for shadow in self.shadow_draws.drain(..) {
            for mut run in [shadow.shapes, shadow.post_blur_cutouts]
                .into_iter()
                .flatten()
            {
                if self.shadow_recorders.len() < recorder_limit
                    && let Some(recorder) = Arc::get_mut(&mut run.recorder)
                {
                    recorder.clear();
                    self.shadow_recorders.push(run.recorder);
                }
            }
        }
        self.rrect_shadows.clear();
        self.draw_ops.clear();
        self.retained_chunks.clear();
        self.retained_spans.clear();
        self.effect_layers.clear();
        self.backdrop_layers.clear();
        self.next_z = 0;
    }

    pub(crate) fn next_z(&mut self) -> usize {
        self.flush_loose();
        self.next_z
    }

    pub(crate) fn push_loose(&mut self, primitive: DrawPrimitive, placement: Placement) {
        if !self.loose.recorder.is_empty() && self.loose.placement != placement {
            self.flush_loose();
        }
        self.loose.placement = placement;
        if let Recorded::Other(other) = self.loose.recorder.push_primitive(primitive) {
            unreachable!("only shapes join a loose run, not {other:?}");
        }
    }

    #[inline]
    pub(crate) fn flush_loose(&mut self) {
        if !self.loose.recorder.is_empty() {
            self.push_loose_run();
        }
    }

    #[inline(never)]
    fn push_loose_run(&mut self) {
        let Some(run) = RunDraw::whole(
            Arc::new(std::mem::take(&mut self.loose.recorder)),
            self.loose.placement.clone(),
        ) else {
            return;
        };
        self.push_run_unflushed(run);
    }

    pub(crate) fn push_run(&mut self, run: RunDraw) {
        self.flush_loose();
        self.push_run_unflushed(run);
    }

    fn push_run_unflushed(&mut self, run: RunDraw) {
        let z_index = self.next_z;
        self.next_z += 1;
        let index = self.runs.len();
        self.runs.push(run);
        self.draw_ops.push(DrawOp {
            z_index,
            kind: DrawOpKind::Run(index),
        });
    }

    pub(crate) fn push_image(&mut self, draw: ImageDraw) {
        self.flush_loose();
        let z_index = self.next_z;
        self.next_z += 1;
        let index = self.images.len();
        self.images.push(ImageDraw {
            alpha: draw.alpha.clamp(0.0, 1.0),
            ..draw
        });
        self.draw_ops.push(DrawOp {
            z_index,
            kind: DrawOpKind::Image(index),
        });
    }

    pub(crate) fn push_text(&mut self, draw: TextDraw) {
        self.flush_loose();
        let z_index = self.next_z;
        self.next_z += 1;
        let index = self.texts.len();
        self.texts.push(draw);
        self.draw_ops.push(DrawOp {
            z_index,
            kind: DrawOpKind::Text(index),
        });
    }

    pub(crate) fn take_shadow_recorder(&mut self) -> Arc<ShapeRecorder> {
        self.shadow_recorders.pop().unwrap_or_default()
    }

    pub(crate) fn push_shadow_draw(&mut self, mut draw: ShadowDraw) {
        self.flush_loose();
        if !draw.requires_surface() {
            for text in &mut draw.texts {
                text.node_id = NodeId(usize::MAX);
            }
        }
        let z_index = self.next_z;
        self.next_z += 1;
        let index = self.shadow_draws.len();
        draw.z_index = z_index;
        self.shadow_draws.push(draw);
        self.draw_ops.push(DrawOp {
            z_index,
            kind: DrawOpKind::Shadow(index),
        });
    }

    pub(crate) fn push_rrect_shadow(&mut self, draw: RRectShadowDraw) {
        self.flush_loose();
        let z_index = self.next_z;
        self.next_z += 1;
        let index = self.rrect_shadows.len();
        self.rrect_shadows.push(draw);
        self.draw_ops.push(DrawOp {
            z_index,
            kind: DrawOpKind::RRectShadow(index),
        });
    }

    pub(crate) fn push_effect_layer(&mut self, layer: EffectLayer) {
        self.flush_loose();
        self.effect_layers.push(layer);
    }

    pub(crate) fn push_backdrop_layer(&mut self, mut layer: BackdropLayer) {
        self.flush_loose();
        layer.z_index = self.next_z;
        self.next_z += 1;
        self.backdrop_layers.push(layer);
    }

    pub(crate) fn push_retained_chunk(&mut self, chunk: crate::retained_pass::RetainedChunkRef) {
        self.flush_loose();
        let z_index = self.next_z;
        self.next_z += 1;
        let index = self.retained_chunks.len();
        self.retained_chunks.push(chunk);
        self.draw_ops.push(DrawOp {
            z_index,
            kind: DrawOpKind::RetainedChunk(index),
        });
    }
}

impl Default for CompositorScene {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "tests/scene_tests.rs"]
mod tests;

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
