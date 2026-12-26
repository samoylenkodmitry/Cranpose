// The areas a window's walk records of the records it draws in place, and
// of those beneath a surface that composites each pixel where it lies: the
// frontend keeps them per target and works each frame's damage out of them.

use cranpose_core::RecordRef;
use cranpose_render_common::{
    graph::ProjectiveTransform,
    primitive_emit::resolve_clip,
    scene_store::{LayerOwnReach, LayerRef, Reach},
};
use cranpose_ui_graphics::{Point, Rect, RenderEffect};

use super::WalkContext;
use crate::{
    rrect_shadow::rrect_shadow_bounds,
    scene::RRectShadowDraw,
    scenes::{SceneWriter, ShadowMark},
    target_state::{AreaKind, Cull, ShownDirectWriter, ShownOwn},
};

// Where a walk that records how it draws each record lies in the space of
// the walk's root: the origin of its space there, and what of the root's
// space the clips above it leave.
#[derive(Clone, Copy)]
pub(super) struct ShownSpace {
    origin: Point,
    clip: Option<Rect>,
}

impl ShownSpace {
    // The space of the walk of a root.
    pub(super) const ROOT: Self = Self {
        origin: Point { x: 0.0, y: 0.0 },
        clip: None,
    };

    // `reach`, in the walk's space, in the root's, within the clips above
    // the walk.
    #[inline]
    fn place(self, reach: Reach) -> Reach {
        let reach = if self.origin.x.to_bits() == 0 && self.origin.y.to_bits() == 0 {
            reach
        } else {
            reach.mapped(|rect| rect.translate(self.origin.x, self.origin.y))
        };
        reach.within(self.clip)
    }
}

// Where the walk of `layer`'s content, which `transform` places in the
// space of the walk of `context` and draws into a surface of its own,
// records how it draws each record: the surface composites each of its
// pixels where it lies, as the layer only moves and draws no effect. `None`
// when the walk of `context` records nothing, or a change beneath `layer`
// changes all its surface writes.
pub(super) fn surface_space(
    visit: &super::Visit<'_>,
    transform: ProjectiveTransform,
    context: &WalkContext<'_>,
) -> Option<ShownSpace> {
    let space = context.settings.shown?;
    let origin = transform
        .as_translation()
        .filter(|_| !context.settings.in_space && visit.graphics.render_effect.is_none())?;
    let clip = context
        .visual_clip
        .map(|clip| clip.translate(space.origin.x, space.origin.y));
    Some(ShownSpace {
        origin: Point::new(space.origin.x + origin.x, space.origin.y + origin.y),
        clip: resolve_clip(space.clip, clip),
    })
}

// How a walk drew a record's subtree, in the space of the walk's root.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ShownArea {
    // In place, or through a surface that composites each pixel where it
    // lies, within the rect.
    Drawn(Rect),
    // Through its own surface, composited within the rect, with no areas of
    // what lies beneath it: a change there changes all of it.
    Composite(Rect),
    // Not at all.
    Hidden,
    // Within bounds the walk does not know.
    Unknown,
}

const SHOWN_KIND_HIDDEN: u8 = 0;
const SHOWN_KIND_DRAWN: u8 = 1;
const SHOWN_KIND_COMPOSITE: u8 = 2;
const SHOWN_KIND_UNKNOWN: u8 = 3;
const SHOWN_KIND_MASK: u8 = 3;
const SHOWN_HAS_ORIGIN: u8 = 1 << 4;
const SHOWN_OWN_EQUALS_AREA: u8 = 1 << 5;

#[inline]
fn encode_shown_area(area: ShownArea) -> (u8, Rect) {
    match area {
        ShownArea::Hidden => (SHOWN_KIND_HIDDEN, Rect::default()),
        ShownArea::Drawn(rect) => (SHOWN_KIND_DRAWN, rect),
        ShownArea::Composite(rect) => (SHOWN_KIND_COMPOSITE, rect),
        ShownArea::Unknown => (SHOWN_KIND_UNKNOWN, Rect::default()),
    }
}

#[inline]
fn decode_shown_area(kind: u8, rect: Rect) -> ShownArea {
    match kind {
        SHOWN_KIND_HIDDEN => ShownArea::Hidden,
        SHOWN_KIND_DRAWN => ShownArea::Drawn(rect),
        SHOWN_KIND_COMPOSITE => ShownArea::Composite(rect),
        _ => ShownArea::Unknown,
    }
}

// A record, how a walk drew it, and where it drew its own draws.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShownRecord {
    pub(crate) record: RecordRef,
    area_rect: Rect,
    own_rect: Rect,
    origin: Point,
    flags: u8,
}

const _: () = assert!(
    size_of::<ShownRecord>() <= 52,
    "ShownRecord stays at most 52 B"
);

impl ShownRecord {
    #[inline]
    pub(crate) fn hidden(record: RecordRef) -> Self {
        Self {
            record,
            area_rect: Rect::default(),
            own_rect: Rect::default(),
            origin: Point::default(),
            flags: SHOWN_OWN_EQUALS_AREA,
        }
    }

    #[inline]
    pub(crate) fn same_area(record: RecordRef, area: ShownArea, origin: Option<Point>) -> Self {
        let (kind, rect) = encode_shown_area(area);
        let mut flags = kind | (kind << 2) | SHOWN_OWN_EQUALS_AREA;
        let origin_point = match origin {
            Some(point) => {
                flags |= SHOWN_HAS_ORIGIN;
                point
            }
            None => Point::default(),
        };
        Self {
            record,
            area_rect: rect,
            own_rect: rect,
            origin: origin_point,
            flags,
        }
    }

    #[inline]
    pub(crate) fn new(
        record: RecordRef,
        area: ShownArea,
        own: ShownArea,
        origin: Option<Point>,
    ) -> Self {
        let (area_kind, area_rect) = encode_shown_area(area);
        let (own_kind, own_rect) = encode_shown_area(own);
        let mut flags = area_kind | (own_kind << 2);
        if area == own {
            flags |= SHOWN_OWN_EQUALS_AREA;
        }
        let origin_point = match origin {
            Some(point) => {
                flags |= SHOWN_HAS_ORIGIN;
                point
            }
            None => Point::default(),
        };
        Self {
            record,
            area_rect,
            own_rect,
            origin: origin_point,
            flags,
        }
    }

    #[inline]
    pub(crate) fn area(self) -> ShownArea {
        decode_shown_area(self.flags & SHOWN_KIND_MASK, self.area_rect)
    }

    #[inline]
    pub(crate) fn own(self) -> ShownArea {
        decode_shown_area((self.flags >> 2) & SHOWN_KIND_MASK, self.own_rect)
    }

    #[inline]
    pub(crate) fn own_equals_area(self) -> bool {
        (self.flags & SHOWN_OWN_EQUALS_AREA) != 0
    }

    #[inline]
    pub(crate) fn origin(self) -> Option<Point> {
        ((self.flags & SHOWN_HAS_ORIGIN) != 0).then_some(self.origin)
    }
}

// Where a walk records its per-record shown areas: omitted, buffered into
// `ShownRecord`s for a culled walk, or written straight into `TargetState`.
pub(crate) enum ShownSink<'a> {
    None,
    Direct(ShownDirectWriter<'a>),
    Buffered(&'a mut Vec<ShownRecord>),
}

impl ShownSink<'_> {
    #[inline]
    pub(crate) fn is_recording(&self) -> bool {
        !matches!(self, Self::None)
    }

    #[inline]
    pub(crate) fn reborrow(&mut self) -> ShownSink<'_> {
        match self {
            Self::None => ShownSink::None,
            Self::Direct(writer) => ShownSink::Direct(writer.reborrow()),
            Self::Buffered(list) => ShownSink::Buffered(list),
        }
    }

    fn write_hidden(&mut self, record: RecordRef) {
        match self {
            Self::None => {}
            Self::Direct(writer) => writer.write_hidden(record),
            Self::Buffered(list) => list.push(ShownRecord::hidden(record)),
        }
    }

    #[inline]
    fn write_reach(
        &mut self,
        record: RecordRef,
        kind: AreaKind,
        reach: Reach,
        own: ShownOwn<Reach>,
        origin: Option<Point>,
    ) {
        match self {
            Self::None => {}
            Self::Direct(writer) => writer.write_reach(record, kind, reach, own, origin),
            Self::Buffered(list) => push_buffered_reach(list, record, kind, reach, own, origin),
        }
    }
}

#[inline(never)]
fn push_buffered_reach(
    list: &mut Vec<ShownRecord>,
    record: RecordRef,
    kind: AreaKind,
    reach: Reach,
    own: ShownOwn<Reach>,
    origin: Option<Point>,
) {
    let area = shown_area(reach, kind == AreaKind::Composite);
    let entry = match own {
        ShownOwn::Empty => ShownRecord::new(record, area, ShownArea::Hidden, origin),
        ShownOwn::SameAsArea => ShownRecord::same_area(record, area, origin),
        ShownOwn::Distinct(own_reach) => {
            ShownRecord::new(record, area, shown_area(own_reach, false), origin)
        }
    };
    list.push(entry);
}

// The cull `layer`'s subtree walks under, from `cull`, its parent's;
// `None` when the walk leaves `layer` out.
#[inline]
pub(super) fn culled<'s>(
    layer: LayerRef<'_>,
    cull: Option<&'s Cull<'s>>,
) -> Option<Option<&'s Cull<'s>>> {
    match cull {
        Some(cull) => cull.step(layer),
        None => Some(None),
    }
}

// Records that the walk drew nothing of `layer`.
#[inline]
pub(super) fn record_hidden(
    layer: LayerRef<'_>,
    context: &WalkContext<'_>,
    out: &mut SceneWriter<'_>,
) {
    if context.settings.shown.is_some() && !context.settings.in_space {
        record_hidden_area(layer, out.shown());
    }
}

#[inline(never)]
fn record_hidden_area(layer: LayerRef<'_>, shown: &mut ShownSink<'_>) {
    shown.write_hidden(layer.store().record_ref(layer.id()));
}

// How a walk drew a record.
#[derive(Clone, Copy)]
pub(super) enum Drawn {
    // In place, with the shadows it pushed since the mark, and its already-resolved
    // translated offset in the walk's space when it has no graphics layer.
    InPlace {
        shadows: ShadowMark,
        direct_offset: Option<Point>,
    },
    // Through a surface of its own whose content the walk keeps no areas
    // of, with the shadows it pushed since the mark.
    Composite(ShadowMark),
    // In place, as a leaf at `offset` in the walk's space: holds no records and
    // pushes no shadow.
    LeafAt(Point),
}

#[derive(Clone, Copy)]
enum DrawnKind {
    InPlace(Option<Point>),
    Composite,
    LeafAt(Point),
}

// Records that the walk drew `layer`, placed at the walk's offset, as
// `drawn` tells.
#[inline]
pub(super) fn record_drawn(
    layer: LayerRef<'_>,
    context: &WalkContext<'_>,
    drawn: Drawn,
    out: &mut SceneWriter<'_>,
) {
    if let Some(space) = context.settings.shown
        && !context.settings.in_space
    {
        let (kind, shadows) = match drawn {
            Drawn::InPlace {
                shadows,
                direct_offset,
            } => (DrawnKind::InPlace(direct_offset), Some(shadows)),
            Drawn::Composite(from) => (DrawnKind::Composite, Some(from)),
            Drawn::LeafAt(offset) => (DrawnKind::LeafAt(offset), None),
        };
        record_drawn_area(
            layer,
            (context, space),
            kind,
            out.shown_with_shadows(shadows),
        );
    }
}

#[inline]
fn place_shown_reach(reach: Reach, origin: Point, clip: Option<Rect>, space: ShownSpace) -> Reach {
    let clipped = reach
        .mapped(|rect| rect.translate(origin.x, origin.y))
        .within(clip);
    space.place(clipped)
}

// Records into `shown` the areas `layer` takes, with the rounded-rect
// `shadows` it pushed, drawn through a surface of its own when `Composite`.
#[inline(never)]
fn record_drawn_area(
    layer: LayerRef<'_>,
    (context, space): (&WalkContext<'_>, ShownSpace),
    kind: DrawnKind,
    (shown, shadows): (&mut ShownSink<'_>, &[RRectShadowDraw]),
) {
    let record = layer.store().record_ref(layer.id());
    if shadows.is_empty()
        && let Some((total_origin, same_own)) = match kind {
            DrawnKind::LeafAt(origin) if !layer.has_graphics_layer() => Some((origin, true)),
            DrawnKind::InPlace(Some(origin)) => Some((origin, false)),
            _ => None,
        }
    {
        let (reach, own_reach) = if same_own {
            (layer.reach(), LayerOwnReach::SameAsReach)
        } else {
            layer.reaches()
        };
        let area = place_shown_reach(reach, total_origin, context.visual_clip, space);
        let origin = Some(Point::new(
            total_origin.x + space.origin.x,
            total_origin.y + space.origin.y,
        ));
        let own = match own_reach {
            LayerOwnReach::Empty => ShownOwn::Empty,
            LayerOwnReach::SameAsReach => ShownOwn::SameAsArea,
            LayerOwnReach::Distinct(own) => ShownOwn::Distinct(place_shown_reach(
                own,
                total_origin,
                context.visual_clip,
                space,
            )),
        };
        shown.write_reach(record, AreaKind::Drawn, area, own, origin);
        return;
    }
    let composite = matches!(kind, DrawnKind::Composite);
    let leaf = matches!(kind, DrawnKind::LeafAt(_));
    let offset = context.offset;
    let shadow_reach = if shadows.is_empty() {
        Reach::Empty
    } else {
        pushed_shadows(shadows, context.settings.raster_scale.nominal())
    };
    let reach = space.place(
        layer
            .extent()
            .reach
            .mapped(|rect| rect.translate(offset.x, offset.y))
            .union(shadow_reach)
            .within(context.visual_clip),
    );
    if composite {
        shown.write_reach(
            record,
            AreaKind::Composite,
            reach,
            ShownOwn::SameAsArea,
            None,
        );
        return;
    }
    let placement = layer.placement();
    let origin = placement.as_translation().map(|origin| {
        Point::new(
            origin.x + offset.x + space.origin.x,
            origin.y + offset.y + space.origin.y,
        )
    });
    // A leaf without a graphics layer draws nothing beside its own
    // draws, where its reach lies: its own area is its area.
    let own = if leaf && !layer.has_graphics_layer() {
        ShownOwn::SameAsArea
    } else {
        ShownOwn::Distinct(
            space.place(
                layer
                    .own_reach()
                    .mapped(|rect| {
                        placement
                            .bounds_for_rect(rect)
                            .translate(offset.x, offset.y)
                    })
                    .within(context.visual_clip),
            ),
        )
    };
    shown.write_reach(record, AreaKind::Drawn, reach, own, origin);
}

fn shown_area(reach: Reach, composite: bool) -> ShownArea {
    match reach {
        Reach::Empty => ShownArea::Hidden,
        Reach::Finite(rect) if composite => ShownArea::Composite(rect),
        Reach::Finite(rect) => ShownArea::Drawn(rect),
        Reach::Unknown => ShownArea::Unknown,
    }
}

// Where the rounded-rect shadows pushed from `from` on draw.
fn pushed_shadows(shadows: &[RRectShadowDraw], scale: f32) -> Reach {
    shadows
        .iter()
        .map(|shadow| match rrect_shadow_bounds(shadow, scale) {
            Some(bounds) => Reach::Finite(bounds),
            None => Reach::Empty,
        })
        .fold(Reach::Empty, Reach::union)
}

// Whether an isolated layer without 3D content or backdrop effects has no
// visible area within `clip`.
pub(super) fn isolated_clipped_away(
    visit: &super::Visit<'_>,
    transform: ProjectiveTransform,
    clip: Option<Rect>,
) -> bool {
    let Some(clip) = clip else { return false };
    let (child, g) = (visit.layer, visit.graphics);
    if g.shadow_elevation > 0.0
        || g.backdrop_effect.is_some()
        || child.has_space()
        || !child.draws_within_bounds()
    {
        return false;
    }
    let pad = g
        .render_effect
        .as_ref()
        .map_or(0.0, RenderEffect::output_padding);
    let b = visit.bounds;
    let reached = transform.bounds_for_rect(Rect {
        x: b.x - pad,
        y: b.y - pad,
        width: b.width + pad * 2.0,
        height: b.height + pad * 2.0,
    });
    outside_clip(reached, clip)
}

// Whether nothing `child`, placed at `bounds`, draws can show inside `clip`.
pub(super) fn clipped_away(child: &super::Visit<'_>, bounds: Rect, clip: Option<Rect>) -> bool {
    clip.is_some_and(|clip| {
        outside_clip(bounds, clip)
            && child.graphics.shadow_elevation <= 0.0
            && child.layer.draws_within_bounds()
    })
}

// Whether `bounds`, widened by the slack a contained draw may take, miss `clip`.
pub(super) fn outside_clip(bounds: Rect, clip: Rect) -> bool {
    let slack = cranpose_render_common::graph::CONTAINED_DRAW_SLACK;
    Rect {
        x: bounds.x - slack,
        y: bounds.y - slack,
        width: bounds.width + slack * 2.0,
        height: bounds.height + slack * 2.0,
    }
    .intersect(clip)
    .is_none()
}
