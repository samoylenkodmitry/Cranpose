use std::{ops::Range, sync::Arc};

use cranpose_core::{NodeId, RecordRef};
pub use cranpose_render_common::graph_scene::{HitRegion, Scene};
use cranpose_render_common::{
    glyph_reach::{InkSpread, glyph_part},
    graph::ProjectiveTransform,
    layer_paint::LayerPaint,
    primitive_emit::ShapeDrawParams,
    scene_store::{ItemRef as RecordItem, LayerRef, RecordChanges, RecordKind},
};
use cranpose_ui::text::SharedTextStyle;
use cranpose_ui_graphics::{
    ArcGeometry, BlendMode, Brush, Color, ColorFilter, CornerRadii, ImageBitmap, ImageSampling,
    LineGeometry, Point, Rect, RoundedCornerShape, Stroke, Trapezoid,
    space::{MeshPicture, MeshPlace, SeenMesh},
};

use crate::{
    draw::RenderItem,
    frame::Frames,
    leaf_runs::{FirstRun, LeafRun},
    pipeline::LightSource,
    rewrite::{Met, Rewrite},
    scene_item::{ItemRef, SceneItem},
    shadow::ShadowDraw,
    shift::Shift,
};

#[derive(Clone, Debug)]
pub(crate) struct DrawShape {
    pub rect: Rect,
    pub snap_anchor: Option<Point>,
    pub snap_to_pixel_grid: bool,
    pub brush: Brush,
    pub outline: Outline,
    pub clip: Option<Rect>,
    pub blend_mode: BlendMode,
}

// What a shape draws of its rect. The parameters a shape comes from hold
// one geometry at a time, so one enum keeps it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Outline {
    // The rect, or the shape rounded within it, filled.
    Fill(Option<RoundedCornerShape>),
    // The edge of the rect, or of the shape rounded within it.
    Stroke(Option<RoundedCornerShape>, Stroke),
    Arc(ArcGeometry),
    Line(LineGeometry),
    Trapezoid(Trapezoid),
}

impl Outline {
    // The rounded shape a fill or a stroke follows.
    pub(crate) fn rounded(self) -> Option<RoundedCornerShape> {
        match self {
            Self::Fill(shape) | Self::Stroke(shape, _) => shape,
            Self::Arc(_) | Self::Line(_) | Self::Trapezoid(_) => None,
        }
    }

    // The geometry `shift` moves, as the pixels of a frame draw it.
    pub(crate) fn shifted(self, shift: Shift) -> Self {
        let (dx, dy) = shift.offset();
        if shift.is_none() {
            self
        } else {
            self.translated(dx, dy)
        }
    }

    fn translated(self, dx: f32, dy: f32) -> Self {
        match self {
            Self::Arc(arc) => Self::Arc(ArcGeometry {
                center: shifted(arc.center, dx, dy),
                ..arc
            }),
            Self::Line(line) => {
                Self::Line(line.placed(shifted(line.start, dx, dy), shifted(line.end, dx, dy), 1.0))
            }
            Self::Trapezoid(trapezoid) => Self::Trapezoid(trapezoid.translate(dx, dy)),
            Self::Fill(_) | Self::Stroke(..) => self,
        }
    }

    // The geometry of `params`: a line, a slice and an arc each stand for
    // the whole shape, and a stroke or a fill follows its rounded shape.
    fn of_params(params: &ShapeDrawParams) -> Self {
        match (params.line, params.trapezoid, params.arc, params.stroke) {
            (Some(line), ..) => Self::Line(line),
            (None, Some(trapezoid), ..) => Self::Trapezoid(trapezoid),
            (None, None, Some(arc), _) => Self::Arc(arc),
            (None, None, None, Some(stroke)) => Self::Stroke(params.shape, stroke),
            (None, None, None, None) => Self::Fill(params.shape),
        }
    }
}

pub(crate) fn shifted(point: Point, dx: f32, dy: f32) -> Point {
    Point::new(point.x + dx, point.y + dy)
}

impl DrawShape {
    pub(crate) fn translated(&self, dx: f32, dy: f32) -> Self {
        Self {
            rect: self.rect.translate(dx, dy),
            snap_anchor: self.snap_anchor.map(|anchor| shifted(anchor, dx, dy)),
            outline: self.outline.translated(dx, dy),
            clip: None,
            ..self.clone()
        }
    }

    // Moves the shape by `shift`, where it keeps its clip.
    pub(crate) fn shift_by(&mut self, shift: Shift) {
        self.rect = shift.rect(self.rect);
        self.snap_anchor = self.snap_anchor.map(|anchor| shift.point(anchor));
        self.outline = self.outline.shifted(shift);
    }

    // Takes the place of `old`. A shape with a solid brush owns nothing, so
    // the old one skips its drop: the brush's drop runs out of line, and a
    // replace moves the whole old shape out for it. The pattern names every
    // field, so a new field that owns memory has to be handled here.
    pub(crate) fn take_place(self, old: &mut Self) {
        let Self {
            rect: _,
            snap_anchor: _,
            snap_to_pixel_grid: _,
            brush,
            outline: _,
            clip: _,
            blend_mode: _,
        } = &*old;
        if matches!(brush, Brush::Solid(_)) {
            std::mem::forget(std::mem::replace(old, self));
        } else {
            drop(std::mem::replace(old, self));
        }
    }

    pub(crate) fn of_params(params: ShapeDrawParams) -> Self {
        Self {
            rect: params.rect,
            snap_anchor: None,
            snap_to_pixel_grid: false,
            outline: Outline::of_params(&params),
            brush: params.brush.into_brush(),
            clip: params.clip,
            blend_mode: params.blend_mode,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TextDraw {
    pub rect: Rect,
    pub snap_anchor: Option<Point>,
    pub text: Arc<cranpose_ui::text::RenderString>,
    // The lines and glyphs, from `rect`'s top left corner.
    pub layout: cranpose_text::TextLayout,
    // Whether the glyphs paint or only their shadows.
    pub ink: cranpose_render_common::text_raster::GlyphInk,
    // The color of glyphs whose style names none, before `layer_paint`.
    pub color: Color,
    // The paint of the layer over every resolved color of the glyphs and
    // their shadows; `None` when the layer leaves every color unchanged.
    pub layer_paint: Option<Box<LayerPaint>>,
    pub text_style: SharedTextStyle,
    // How far past the outlines the glyphs in `text_style` put ink.
    pub spread: InkSpread,
    pub scale: f32,
    pub clip: Option<Rect>,
}

#[derive(Clone)]
pub(crate) struct ImageDraw {
    pub rect: Rect,
    pub snap_anchor: Option<Point>,
    pub image: ImageBitmap,
    pub alpha: f32,
    pub color_filter: Option<ColorFilter>,
    pub sampling: ImageSampling,
    pub clip: Option<Rect>,
    pub blend_mode: BlendMode,
    pub src_rect: Option<Rect>,
    pub place: ImagePlace,
}

// Where an image's `rect` lies.
#[derive(Debug, PartialEq)]
pub(crate) enum ImagePlace {
    // In device pixels.
    Flat,
    // Turned or mirrored, by this map to device pixels.
    Turned(ProjectiveTransform),
    // On a mesh, which the whole image covers.
    OnMesh(MeshPlace, MeshPicture),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct BackdropBlurDraw {
    pub rect: Rect,
    pub snap_anchor: Option<Point>,
    pub radii: Option<CornerRadii>,
    pub clip: Option<Rect>,
    pub radius_x: f32,
    pub radius_y: f32,
}

impl TextDraw {
    pub(crate) fn layer_paint(&self) -> &LayerPaint {
        const NONE: LayerPaint = LayerPaint::NONE;
        self.layer_paint.as_deref().unwrap_or(&NONE)
    }

    pub(crate) fn layer_paint_of(
        layer: &cranpose_ui_graphics::GraphicsLayer,
    ) -> Option<Box<LayerPaint>> {
        #[cold]
        #[inline(never)]
        fn boxed(layer: &cranpose_ui_graphics::GraphicsLayer) -> Box<LayerPaint> {
            Box::new(LayerPaint::of(layer))
        }
        (layer.alpha != 1.0 || layer.color_filter.is_some()).then(|| boxed(layer))
    }

    // Moves the text by `shift`, where it keeps its clip.
    pub(crate) fn shift_by(&mut self, shift: Shift) {
        self.rect = shift.rect(self.rect);
        self.snap_anchor = self.snap_anchor.map(|anchor| shift.point(anchor));
    }

    // The part of `rect`, where the text draws from its top left corner,
    // in which its glyphs and their shadows draw.
    pub(crate) fn glyph_reach(&self, rect: Rect) -> Rect {
        glyph_part(rect, &self.layout, self.scale, self.spread)
    }

    pub(crate) fn translated(&self, dx: f32, dy: f32) -> Self {
        Self {
            rect: self.rect.translate(dx, dy),
            snap_anchor: self.snap_anchor.map(|anchor| shifted(anchor, dx, dy)),
            clip: None,
            ..self.clone()
        }
    }
}

// Out of line: each copy of an image that lies on no mesh passes it by.
impl Clone for ImagePlace {
    #[inline(never)]
    fn clone(&self) -> Self {
        match self {
            Self::Flat => Self::Flat,
            Self::Turned(transform) => Self::Turned(*transform),
            Self::OnMesh(place, picture) => Self::OnMesh(place.clone(), picture.clone()),
        }
    }
}

impl ImageDraw {
    // Moves the image by `shift`, where it keeps its clip.
    pub(crate) fn shift_by(&mut self, shift: Shift) {
        let (dx, dy) = shift.offset();
        match &mut self.place {
            ImagePlace::Turned(transform) => {
                *transform = transform.then(ProjectiveTransform::translation(dx, dy));
            }
            ImagePlace::OnMesh(place, _) => place.translate(dx, dy),
            ImagePlace::Flat => self.rect = shift.rect(self.rect),
        }
        self.snap_anchor = self.snap_anchor.map(|anchor| shift.point(anchor));
    }

    pub(crate) fn translated(&self, dx: f32, dy: f32) -> Self {
        let mut moved = self.clone();
        let clip = moved.clip.take();
        match &mut moved.place {
            ImagePlace::Turned(transform) => {
                *transform = transform.then(ProjectiveTransform::translation(dx, dy));
            }
            ImagePlace::OnMesh(place, _) => {
                place.translate(dx, dy);
                // A mesh near the eye reaches far past what shows of it.
                moved.clip = clip.map(|clip| clip.translate(dx, dy));
            }
            ImagePlace::Flat => moved.rect = moved.rect.translate(dx, dy),
        }
        moved.snap_anchor = moved.snap_anchor.map(|anchor| shifted(anchor, dx, dy));
        moved
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ItemCounts {
    pub order: usize,
    pub shapes: usize,
    pub images: usize,
    pub texts: usize,
    pub shadows: usize,
    pub backdrop_blurs: usize,
}

impl ItemCounts {
    pub(crate) fn since(self, start: Self) -> Self {
        Self {
            order: self.order - start.order,
            shapes: self.shapes - start.shapes,
            images: self.images - start.images,
            texts: self.texts - start.texts,
            shadows: self.shadows - start.shadows,
            backdrop_blurs: self.backdrop_blurs - start.backdrop_blurs,
        }
    }

    // The counts after a run of `removed` items before them gave way to a
    // run of `added`.
    pub(crate) fn shifted(self, removed: Self, added: Self) -> Self {
        Self {
            order: self.order - removed.order + added.order,
            shapes: self.shapes - removed.shapes + added.shapes,
            images: self.images - removed.images + added.images,
            texts: self.texts - removed.texts + added.texts,
            shadows: self.shadows - removed.shadows + added.shadows,
            backdrop_blurs: self.backdrop_blurs - removed.backdrop_blurs + added.backdrop_blurs,
        }
    }

    pub(crate) fn moved(self, from: Self, to: Self) -> Self {
        Self {
            order: to.order + self.order.saturating_sub(from.order),
            shapes: to.shapes + self.shapes.saturating_sub(from.shapes),
            images: to.images + self.images.saturating_sub(from.images),
            texts: to.texts + self.texts.saturating_sub(from.texts),
            shadows: to.shadows + self.shadows.saturating_sub(from.shadows),
            backdrop_blurs: to.backdrop_blurs
                + self.backdrop_blurs.saturating_sub(from.backdrop_blurs),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct SubtreeExtent {
    pub records: usize,
    pub items: ItemCounts,
    pub passed_down: usize,
}

// What a subtree takes from the layers above it, against what it took when it
// pushed last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Inherited {
    Same,
    Changed,
}

#[derive(Clone)]
pub(crate) struct PassedDown {
    pub transform: ProjectiveTransform,
    pub paint: LayerPaint,
    pub clip: Option<Rect>,
    pub snap_anchor: Option<Point>,
    pub translated: bool,
    // Whether the container's subtree can move as a frame when only the
    // offset it moves its children by changes.
    pub framed: bool,
    // Whether the children lie in the space of a scene, which draws those of
    // them that have a place of their own in it.
    pub in_space: bool,
}

impl PassedDown {
    // Whether the children take the same from `self` and `other`, whatever
    // either says of the container as a frame.
    fn same_for_children(&self, other: &Self) -> bool {
        self.transform == other.transform
            && self.paint.alpha().to_bits() == other.paint.alpha().to_bits()
            && self.paint.color_filter() == other.paint.color_filter()
            && self.clip == other.clip
            && self.snap_anchor == other.snap_anchor
            && self.translated == other.translated
            && self.in_space == other.in_space
    }

    // Whether the children take the same now as from `held`, what the
    // container passed down before. Those that hold still then stay, and with
    // them a node that the clip cut away when they pushed: a container that
    // was no frame becomes none before all its children push again.
    pub(crate) fn against(&mut self, held: Option<&Self>) -> Inherited {
        let Some(held) = held.filter(|held| self.same_for_children(held)) else {
            return Inherited::Changed;
        };
        self.framed &= held.framed;
        Inherited::Same
    }
}

// A node of the graph a scene keeps a record of: a layer with its subtree,
// or a node drawn in its parent's layer.
#[derive(Clone, Copy)]
pub(crate) enum Subtree<'a> {
    Layer(LayerRef<'a>),
    Inline(LayerRef<'a>),
}

impl<'a> Subtree<'a> {
    // The subtree of `record`, a child record of a layer.
    pub(crate) fn of_record(record: LayerRef<'a>) -> Self {
        match record.kind() {
            RecordKind::Leaf => Self::Inline(record),
            RecordKind::Layer | RecordKind::Wrapper | RecordKind::DrawGroup => Self::Layer(record),
        }
    }

    // The node `child`, an item of a record, draws, when it draws one.
    pub(crate) fn of_child(child: RecordItem<'a>) -> Option<Self> {
        match child {
            RecordItem::Layer(layer) => Some(Self::Layer(layer)),
            RecordItem::Leaf(leaf) => Some(Self::Inline(leaf)),
            RecordItem::Draw(_)
            | RecordItem::Text(_)
            | RecordItem::Run(_)
            | RecordItem::Shape(_) => None,
        }
    }

    // The node and the node whose outer draws it wraps.
    #[inline]
    pub(crate) fn identity(self) -> (Option<NodeId>, Option<NodeId>) {
        match self {
            Self::Layer(layer) => layer.identity(),
            Self::Inline(leaf) => (leaf.owner(), None),
        }
    }

    // What the subtree and its node were at their last changes.
    #[inline]
    pub(crate) fn changes(self) -> RecordChanges {
        match self {
            Self::Layer(layer) | Self::Inline(layer) => layer.changes(),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct SubtreeItems {
    /// The layer's node and the node whose outer draws it wraps.
    pub identity: (Option<NodeId>, Option<NodeId>),
    /// The layer's change numbers when it pushed the items: its subtree's,
    /// its own, which a change beneath it leaves, and its place in its
    /// parent's layer.
    pub changes: RecordChanges,
    /// Where [`RasterScene::passed_down`] holds what the layer passed to its
    /// child layers, when it has any.
    pub passed_down: Option<usize>,
    /// Where [`RasterScene::leaf_runs`] holds the notes on the layer's owned
    /// leaves, when it has any.
    pub leaves: Option<FirstRun>,
    /// The index of the first record after the subtree's, its descendants'
    /// included.
    pub end: usize,
    pub start: ItemCounts,
    pub stop: ItemCounts,
}

pub(crate) struct RasterScene {
    pub shapes: Vec<DrawShape>,
    pub images: Vec<ImageDraw>,
    pub texts: Vec<TextDraw>,
    pub shadows: Vec<ShadowDraw>,
    pub backdrop_blurs: Vec<BackdropBlurDraw>,
    /// Every item in the order it was pushed, which is the order it draws in.
    pub order: Vec<RenderItem>,
    /// A record for each layer the scene was built from, in the order the
    /// layers were visited: a layer's descendants follow it.
    pub subtrees: Vec<SubtreeItems>,
    /// What the layers with child layers passed down to them.
    pub passed_down: Vec<PassedDown>,
    // Where the items of the owned leaves lie, of each layer with notes.
    pub(crate) leaf_runs: Vec<LeafRun>,
    // The subtrees whose items draw shifted from where they were pushed.
    pub(crate) frames: Frames,
    // How many times a push passed over a node whose clip left nothing of it
    // to draw: the node's items are not in the scene, and where it moves to
    // they would show.
    pub(crate) culled: u32,
    /// The scale and the root's size the walk started from, which the
    /// shadow light comes from.
    pub start: Option<LightSource>,
    pub(crate) kept: Vec<Range<usize>>,
    // The surfaces of the scenes that push now, which none holds in between:
    // the room for them stays.
    pub(crate) seen: Vec<SeenMesh>,
    // While the scene is built again in its own storage: the pictures its
    // meshes showed.
    pub(crate) pictures: Vec<MeshPicture>,
    // The snap anchor of the layer whose draws push now, which their items
    // take.
    pub(crate) snap_anchor: Option<Point>,
    // While a changed subtree pushes again over its old items: where.
    pub(crate) rewrite: Option<Box<Rewrite>>,
    // By record row, one past the place of the record's entry in `subtrees`
    // and zero for none: where the update of a changed record starts, with
    // no walk to it. An entry may name a place another record took since;
    // `route` checks.
    routes: Vec<u32>,
    // Whether `subtrees` changed its records' places since `routes` was
    // filled.
    pub(crate) routes_stale: bool,
}

#[expect(clippy::multiple_inherent_impl, reason = "item reach in draw/reach")]
impl RasterScene {
    pub(crate) fn new() -> Self {
        Self {
            shapes: Vec::new(),
            images: Vec::new(),
            texts: Vec::new(),
            shadows: Vec::new(),
            backdrop_blurs: Vec::new(),
            order: Vec::new(),
            subtrees: Vec::new(),
            passed_down: Vec::new(),
            leaf_runs: Vec::new(),
            frames: Frames::default(),
            culled: 0,
            start: None,
            kept: Vec::new(),
            seen: Vec::new(),
            pictures: Vec::new(),
            snap_anchor: None,
            rewrite: None,
            routes: Vec::new(),
            routes_stale: true,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.shapes.clear();
        self.images.clear();
        self.texts.clear();
        self.shadows.clear();
        self.backdrop_blurs.clear();
        self.order.clear();
        self.subtrees.clear();
        self.passed_down.clear();
        self.leaf_runs.clear();
        self.frames.clear();
        self.start = None;
        self.kept.clear();
        self.routes_stale = true;
    }

    // Holds the pictures of the meshes of `previous`, or of this scene, past
    // a `clear`.
    pub(crate) fn keep_pictures(&mut self, previous: Option<&Self>) {
        for draw in previous.map_or(&self.images, |previous| &previous.images) {
            if let ImagePlace::OnMesh(_, picture) = &draw.place {
                self.pictures.push(picture.clone());
            }
        }
    }

    // The place in `subtrees` of the entry of `record`, when the scene
    // holds one.
    pub(crate) fn route(&self, record: RecordRef) -> Option<usize> {
        let place = (*self.routes.get(record.id.index())? as usize).checked_sub(1)?;
        (self.subtrees.get(place)?.changes.record() == record).then_some(place)
    }

    // Fills the routes again when the records' places changed.
    pub(crate) fn refresh_routes(&mut self) {
        if self.routes_stale {
            self.routes.clear();
            self.route_records(0..self.subtrees.len());
            self.routes_stale = false;
        }
    }

    // Notes the places of the records `places` holds.
    pub(crate) fn route_records(&mut self, places: Range<usize>) {
        for place in places {
            let Some(entry) = self.subtrees.get(place) else {
                return;
            };
            let row = entry.changes.record().id.index();
            if row >= self.routes.len() {
                self.routes.resize(row + 1, 0);
            }
            self.routes[row] = u32::try_from(place + 1).unwrap_or(0);
        }
    }

    pub(crate) fn counts(&self) -> ItemCounts {
        if let Some(rewrite) = &self.rewrite {
            return rewrite.counts();
        }
        ItemCounts {
            order: self.order.len(),
            shapes: self.shapes.len(),
            images: self.images.len(),
            texts: self.texts.len(),
            shadows: self.shadows.len(),
            backdrop_blurs: self.backdrop_blurs.len(),
        }
    }

    // The item `item` of the draw order stands for.
    pub(crate) fn item(&self, item: RenderItem) -> ItemRef<'_> {
        match item {
            RenderItem::Shape(index) => ItemRef::Shape(&self.shapes[index]),
            RenderItem::Image(index) => ItemRef::Image(&self.images[index]),
            RenderItem::Text(index) => ItemRef::Text(&self.texts[index]),
            RenderItem::Shadow(index) => ItemRef::Shadow(&self.shadows[index]),
            RenderItem::BackdropBlur(index) => ItemRef::BackdropBlur(&self.backdrop_blurs[index]),
        }
    }

    pub(crate) fn open_subtree(&mut self, subtree: Subtree<'_>) -> usize {
        let counts = self.counts();
        let record = SubtreeItems {
            identity: subtree.identity(),
            changes: subtree.changes(),
            passed_down: None,
            leaves: None,
            end: 0,
            start: counts,
            stop: counts,
        };
        if let Some(rewrite) = self.rewrite.as_deref_mut() {
            return rewrite.place_record(&mut self.subtrees, record);
        }
        let index = self.subtrees.len();
        self.subtrees.push(SubtreeItems {
            end: index + 1,
            ..record
        });
        index
    }

    // Meets `subtree` in the subtree being rewritten, if one is.
    #[inline]
    pub(crate) fn meet(&mut self, subtree: Subtree<'_>, inherited: Inherited) -> Option<Met> {
        let rewrite = self.rewrite.as_deref_mut()?;
        Some(rewrite.meet(&self.subtrees, subtree.changes(), inherited))
    }

    // What the rewritten record passed down before, the entry at `entry`,
    // when its next one takes that place.
    pub(crate) fn passed_down_at(&self, entry: usize) -> Option<&PassedDown> {
        (self.rewrite.as_deref())
            .is_some_and(|rewrite| rewrite.notes_over(entry))
            .then(|| self.passed_down.get(entry))?
    }

    // Notes that a push passed over a node whose clip left nothing of it.
    pub(crate) fn note_culled(&mut self) {
        self.culled = self.culled.wrapping_add(1);
    }

    // Ends the subtree's chance to be a frame, when a push passed over a node
    // since `culled`, the count when a frame root's push began: its items lack the
    // nodes the clip cut away, which a shift would bring into view.
    #[inline]
    pub(crate) fn forget_frame_if_culled(&mut self, index: usize, culled: Option<u32>) {
        if culled.is_some_and(|culled| self.culled != culled) {
            self.forget_frame(index);
        }
    }

    #[cold]
    #[inline(never)]
    fn forget_frame(&mut self, index: usize) {
        let Some(at) = self.record_mut(index).and_then(|record| record.passed_down) else {
            return;
        };
        let entry = match self.rewrite.as_deref_mut() {
            Some(rewrite) => rewrite.passed_down_mut(&mut self.passed_down, at),
            None => self.passed_down.get_mut(at),
        };
        if let Some(entry) = entry {
            entry.framed = false;
        }
    }

    pub(crate) fn note_passed_down(&mut self, index: usize, passed_down: PassedDown) {
        let at = match self.rewrite.as_deref_mut() {
            Some(rewrite) => rewrite.place_passed_down(&mut self.passed_down, passed_down),
            None => {
                self.passed_down.push(passed_down);
                self.passed_down.len() - 1
            }
        };
        if let Some(record) = self.record_mut(index) {
            record.passed_down = Some(at);
        }
    }

    pub(crate) fn close_subtree(&mut self, index: usize) {
        let end = self
            .rewrite
            .as_deref()
            .map_or(self.subtrees.len(), Rewrite::record_count);
        let stop = self.counts();
        if let Some(record) = self.record_mut(index) {
            record.end = end;
            record.stop = stop;
        }
    }

    // The record `index`, wherever a rewrite put it.
    fn record_mut(&mut self, index: usize) -> Option<&mut SubtreeItems> {
        match self.rewrite.as_deref_mut() {
            Some(rewrite) => rewrite.record_mut(&mut self.subtrees, index),
            None => self.subtrees.get_mut(index),
        }
    }

    pub(crate) fn copy_subtrees(&mut self, old: &Self, records: Range<usize>, stop: ItemCounts) {
        let Some(from) = old.subtrees.get(records.start).map(|first| first.start) else {
            return;
        };
        let to = self.counts();
        let run = |start: usize, stop: usize| start..stop.max(start);
        self.shapes.extend_from_slice(
            old.shapes
                .get(run(from.shapes, stop.shapes))
                .unwrap_or_default(),
        );
        self.images.extend_from_slice(
            old.images
                .get(run(from.images, stop.images))
                .unwrap_or_default(),
        );
        self.texts.extend_from_slice(
            old.texts
                .get(run(from.texts, stop.texts))
                .unwrap_or_default(),
        );
        self.shadows.extend_from_slice(
            old.shadows
                .get(run(from.shadows, stop.shadows))
                .unwrap_or_default(),
        );
        self.backdrop_blurs.extend_from_slice(
            old.backdrop_blurs
                .get(run(from.backdrop_blurs, stop.backdrop_blurs))
                .unwrap_or_default(),
        );
        let moved = |index: usize, from: usize, to: usize| to + index.saturating_sub(from);
        // A run that lands where it was in the old scene, as every run
        // before the first change does, keeps its indices.
        let base = self.subtrees.len();
        let first = records.start;
        let in_place = from == to && first == base;
        let order = old
            .order
            .get(run(from.order, stop.order))
            .unwrap_or_default();
        if in_place {
            let kept = self.order.len()..self.order.len() + order.len();
            match self.kept.last_mut() {
                Some(last) if last.end == kept.start => last.end = kept.end,
                _ if !kept.is_empty() => self.kept.push(kept),
                _ => {}
            }
            self.order.extend_from_slice(order);
        } else {
            self.order
                .extend(order.iter().map(|&item| remap_item(item, from, to)));
        }
        self.subtrees
            .extend_from_slice(old.subtrees.get(records).unwrap_or_default());
        let passed_down = &mut self.passed_down;
        for record in self.subtrees.get_mut(base..).unwrap_or_default() {
            if !in_place {
                record.end = moved(record.end, first, base);
                record.start = record.start.moved(from, to);
                record.stop = record.stop.moved(from, to);
            }
            record.leaves = None;
            record.passed_down = record
                .passed_down
                .and_then(|at| old.passed_down.get(at))
                .map(|copied| {
                    passed_down.push(copied.clone());
                    passed_down.len() - 1
                });
        }
    }

    pub(crate) fn subtree_span(&self, record: usize) -> Option<(SubtreeExtent, usize)> {
        let head = self.subtrees.get(record)?;
        let records = self.subtrees.get(record..head.end)?;
        let mut passed_down = records.iter().filter_map(|record| record.passed_down);
        let first = passed_down.next();
        let count = usize::from(first.is_some()) + passed_down.count();
        let last = records.iter().rev().find_map(|record| record.passed_down);
        if let (Some(first), Some(last)) = (first, last)
            && last + 1 != first + count
        {
            return None;
        }
        let extent = SubtreeExtent {
            records: records.len(),
            items: head.stop.since(head.start),
            passed_down: count,
        };
        Some((extent, first.unwrap_or(0)))
    }

    pub(crate) fn push_draw_shape(&mut self, shape: DrawShape) {
        self.push_item(shape);
    }

    // Queues `item` to draw over everything queued before, snapped as the
    // layer whose draws push now; while a subtree is rewritten, in the
    // place it takes there.
    pub(crate) fn push_item<T: SceneItem>(&mut self, mut item: T) {
        if let Some(anchor) = self.snap_anchor {
            item.snap_to(anchor);
        }
        if let Some(mut rewrite) = self.rewrite.take() {
            // The old item in the place stays until the new one is compared
            // with it; an unchanged slot skips replacing it.
            match rewrite.place(self, &item) {
                crate::rewrite::Placement::Unchanged => {}
                crate::rewrite::Placement::Replaced(slot) => {
                    item.take_place(&mut T::lists(self).0[slot]);
                }
                crate::rewrite::Placement::Spill => rewrite.spill(item),
            }
            self.rewrite = Some(rewrite);
            return;
        }
        self.append_item(item);
    }

    // Appends `item` when the scene builds anew or spills during a rewrite.
    // Kept out of line of `push_item`, whose code the ESP32 holds in IRAM
    // and runs mostly in the in-place rewrite path.
    #[inline(never)]
    pub(crate) fn append_item<T: SceneItem>(&mut self, item: T) {
        let (list, order) = T::lists(self);
        order.push(T::item(list.len()));
        list.push(item);
    }

    pub(crate) fn push_shape(
        &mut self,
        rect: Rect,
        brush: Brush,
        shape: Option<RoundedCornerShape>,
        clip: Option<Rect>,
        blend_mode: BlendMode,
    ) {
        self.push_draw_shape(DrawShape {
            rect,
            snap_anchor: None,
            snap_to_pixel_grid: false,
            brush,
            outline: Outline::Fill(shape),
            clip,
            blend_mode,
        });
    }

    pub(crate) fn push_shadow(&mut self, draw: ShadowDraw) {
        self.push_item(draw);
    }

    pub(crate) fn push_backdrop_blur(&mut self, draw: BackdropBlurDraw) {
        self.push_item(draw);
    }

    pub(crate) fn push_pixel_snapped_shape(
        &mut self,
        rect: Rect,
        brush: Brush,
        shape: Option<RoundedCornerShape>,
        clip: Option<Rect>,
        blend_mode: BlendMode,
    ) {
        self.push_draw_shape(DrawShape {
            rect,
            snap_anchor: None,
            snap_to_pixel_grid: true,
            brush,
            outline: Outline::Fill(shape),
            clip,
            blend_mode,
        });
    }

    pub(crate) fn push_shape_params(&mut self, params: ShapeDrawParams) {
        self.push_draw_shape(DrawShape::of_params(params));
    }

    pub(crate) fn push_image(&mut self, draw: ImageDraw) {
        self.push_item(ImageDraw {
            alpha: draw.alpha.clamp(0.0, 1.0),
            ..draw
        });
    }

    pub(crate) fn push_surface_image(
        &mut self,
        image: ImageBitmap,
        rect: Rect,
        transform: Option<ProjectiveTransform>,
        clip: Option<Rect>,
        alpha: f32,
    ) {
        let (sampling, place) = match transform {
            Some(transform) => (ImageSampling::Linear, ImagePlace::Turned(transform)),
            None => (ImageSampling::Nearest, ImagePlace::Flat),
        };
        self.push_item(ImageDraw {
            rect,
            snap_anchor: None,
            image,
            alpha,
            color_filter: None,
            sampling,
            clip,
            blend_mode: BlendMode::SrcOver,
            src_rect: None,
            place,
        });
    }

    pub(crate) fn push_text(&mut self, draw: TextDraw) {
        self.push_item(draw);
    }
}

impl Default for RasterScene {
    fn default() -> Self {
        Self::new()
    }
}

fn remap_item(item: RenderItem, from: ItemCounts, to: ItemCounts) -> RenderItem {
    let moved = |index: usize, from: usize, to: usize| to + index.saturating_sub(from);
    match item {
        RenderItem::Shape(index) => RenderItem::Shape(moved(index, from.shapes, to.shapes)),
        RenderItem::Image(index) => RenderItem::Image(moved(index, from.images, to.images)),
        RenderItem::Text(index) => RenderItem::Text(moved(index, from.texts, to.texts)),
        RenderItem::Shadow(index) => RenderItem::Shadow(moved(index, from.shadows, to.shadows)),
        RenderItem::BackdropBlur(index) => {
            RenderItem::BackdropBlur(moved(index, from.backdrop_blurs, to.backdrop_blurs))
        }
    }
}
