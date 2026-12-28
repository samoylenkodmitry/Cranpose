// The areas a window's walk records of the records it draws in place, and
// of those beneath a surface that composites each pixel where it lies: the
// frontend keeps them per target and works each frame's damage out of them.

use cranpose_render_common::{
    graph::ProjectiveTransform,
    primitive_emit::resolve_clip,
    scene_store::{LayerOwnReach, LayerRef, Reach},
};
use cranpose_ui_graphics::{Point, Rect, RenderEffect};

use super::{Visit, WalkContext};
use crate::{
    rrect_shadow::rrect_shadow_bounds,
    scene::RRectShadowDraw,
    scenes::{SceneWriter, ShadowMark},
    target_state::{
        AreaKind, Cull, PixelBox, ShownOwn, ShownSink, layer_placement, own_hard_clip,
        subtree_shifts_clip,
    },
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

    #[inline]
    fn is_root(self) -> bool {
        self.clip.is_none() && self.origin.x.to_bits() == 0 && self.origin.y.to_bits() == 0
    }

    // `reach`, in the walk's space, in the root's, within the clips above
    // the walk.
    #[inline]
    fn place(self, reach: Reach) -> Reach {
        place_in_root(reach, self.origin, self.clip)
    }
}

// `local`, translated by `origin` into root space, intersected with `outer`.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn combine_clip(outer: Option<Rect>, local: Option<Rect>, origin: Point) -> Option<Rect> {
    resolve_clip(outer, local.map(|clip| clip.translate(origin.x, origin.y)))
}

// Whether this walk tracks target-space shown areas for its layers.
#[inline]
pub(super) fn tracks_shown(context: &WalkContext<'_>) -> bool {
    context.settings.shown.is_some() && !context.settings.in_space
}

// Narrows the sink's inherited clip box when entering a hard-clipped layer,
// returning the previous box to restore on exit.
#[cold]
#[inline(never)]
pub(super) fn push_shown_clip(
    context: &WalkContext<'_>,
    own_clip: Rect,
    shown: Option<&mut ShownSink<'_>>,
) -> Option<PixelBox> {
    let space = context.settings.shown?;
    let shown = shown?;
    Some(shown.push_clip(own_clip.translate(space.origin.x, space.origin.y)))
}

// Restores the sink's inherited clip box when leaving a hard-clipped layer.
#[inline]
pub(super) fn restore_shown_clip(prev: Option<PixelBox>, shown: Option<&mut ShownSink<'_>>) {
    if let (Some(prev), Some(shown)) = (prev, shown) {
        shown.restore_clip(prev);
    }
}

// Widens the sink's inherited clip box while entering an isolated surface
// whose compositor translates its clip by up to half a pixel on rigid snap.
#[cold]
#[inline(never)]
pub(super) fn push_snapped_surface_clip(
    context: &WalkContext<'_>,
    shown: Option<&mut ShownSink<'_>>,
) -> Option<(PixelBox, u8)> {
    let space = context
        .settings
        .shown
        .filter(|_| !context.settings.in_space)?;
    let shown = shown?;
    let outer_clip = combine_clip(space.clip, context.visual_clip, space.origin);
    Some(shown.push_snapped_surface(outer_clip))
}

// Restores the sink's clip box and snap depth after leaving an isolated surface.
#[inline]
pub(super) fn restore_snapped_surface_clip(
    prev: Option<(PixelBox, u8)>,
    shown: Option<&mut ShownSink<'_>>,
) {
    if let (Some(prev), Some(shown)) = (prev, shown) {
        shown.restore_snapped_surface(prev);
    }
}

// Where the walk of `layer`'s content, which `transform` places in the
// space of the walk of `context` and draws into a surface of its own,
// records how it draws each record: the surface composites each of its
// pixels where it lies, as the layer only moves and draws no effect. `None`
// when the walk of `context` records nothing, or a change beneath `layer`
// changes all its surface writes.
pub(super) fn surface_space(
    visit: &Visit<'_>,
    transform: ProjectiveTransform,
    context: &WalkContext<'_>,
) -> Option<ShownSpace> {
    let space = context.settings.shown?;
    let origin = transform
        .as_translation()
        .filter(|_| !context.settings.in_space && visit.graphics.render_effect.is_none())?;
    Some(ShownSpace {
        origin: Point::new(space.origin.x + origin.x, space.origin.y + origin.y),
        clip: combine_clip(space.clip, context.visual_clip, space.origin),
    })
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
    out: &mut SceneWriter<'_, '_>,
) {
    if context.settings.shown.is_some() && !context.settings.in_space {
        record_hidden_area(layer, out.shown());
    }
}

#[inline(never)]
fn record_hidden_area(layer: LayerRef<'_>, shown: Option<&mut ShownSink<'_>>) {
    if let Some(shown) = shown {
        shown.write_hidden(layer.store().record_ref(layer.id()));
    }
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
    // Through a surface of its own whose content was tracked in place: the
    // sink's snap depth was already bumped for its clipped surface.
    IsolatedInPlace(ShadowMark),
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
    IsolatedInPlace,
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
    out: &mut SceneWriter<'_, '_>,
) {
    if let Some(space) = context.settings.shown
        && !context.settings.in_space
    {
        let (kind, shadows) = match drawn {
            Drawn::InPlace {
                shadows,
                direct_offset,
            } => (DrawnKind::InPlace(direct_offset), Some(shadows)),
            Drawn::IsolatedInPlace(from) => (DrawnKind::IsolatedInPlace, Some(from)),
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

#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn place_in_root(reach: Reach, origin: Point, clip: Option<Rect>) -> Reach {
    reach
        .mapped(|rect| rect.translate(origin.x, origin.y))
        .within(clip)
}

// Records into `shown` the areas `layer` takes, with the rounded-rect
// `shadows` it pushed, drawn through a surface of its own when `Composite`.
#[inline(never)]
fn record_drawn_area(
    layer: LayerRef<'_>,
    (context, space): (&WalkContext<'_>, ShownSpace),
    kind: DrawnKind,
    (shown, shadows): (Option<&mut ShownSink<'_>>, &[RRectShadowDraw]),
) {
    let Some(shown) = shown else {
        return;
    };
    let fast = if shadows.is_empty() && !layer.clip_to_bounds() {
        match kind {
            DrawnKind::LeafAt(origin) if !layer.has_graphics_layer() => Some((origin, true)),
            DrawnKind::InPlace(Some(origin))
                if !shown.is_clipped() || layer.flat_retainable_items().0 =>
            {
                Some((origin, false))
            }
            _ => None,
        }
    } else {
        None
    };
    let Some((total_origin, same_own)) = fast else {
        record_drawn_area_slow(layer, (context, space), kind, (shown, shadows));
        return;
    };
    let record = layer.store().record_ref(layer.id());
    let (reach, own_reach) = if same_own {
        (layer.reach(), LayerOwnReach::SameAsReach)
    } else {
        layer.reaches()
    };
    let (root_origin, outer_clip) = if space.is_root() {
        (total_origin, context.visual_clip)
    } else {
        (
            Point::new(
                total_origin.x + space.origin.x,
                total_origin.y + space.origin.y,
            ),
            combine_clip(space.clip, context.visual_clip, space.origin),
        )
    };
    let area = place_in_root(reach, root_origin, outer_clip);
    let own = match own_reach {
        LayerOwnReach::Empty => ShownOwn::Empty,
        LayerOwnReach::SameAsReach => ShownOwn::SameAsArea,
        LayerOwnReach::Distinct(own) => {
            ShownOwn::Distinct(place_in_root(own, root_origin, outer_clip))
        }
    };
    shown.write_reach(record, AreaKind::Drawn, (area, own), Some(root_origin));
}

#[cold]
#[inline(never)]
fn record_drawn_area_slow(
    layer: LayerRef<'_>,
    (context, space): (&WalkContext<'_>, ShownSpace),
    kind: DrawnKind,
    (shown, shadows): (&mut ShownSink<'_>, &[RRectShadowDraw]),
) {
    let record = layer.store().record_ref(layer.id());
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
    let (area_kind, own, origin, own_clip) = if composite {
        (AreaKind::Composite, ShownOwn::SameAsArea, None, None)
    } else {
        let placement = layer_placement(layer);
        let origin = placement.as_translation().map(|origin| {
            Point::new(
                origin.x + offset.x + space.origin.x,
                origin.y + offset.y + space.origin.y,
            )
        });
        let own_clip = origin
            .filter(|_| shadows.is_empty())
            .and_then(|root_origin| {
                own_hard_clip(layer).map(|clip| clip.translate(root_origin.x, root_origin.y))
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
        (AreaKind::Drawn, own, origin, own_clip)
    };
    // Snapped round-rect shadows shift their clip by up to half a pixel, so
    // leave shadow-bearing records unclamped to preserve the full margin.
    // Direct containers holding an isolated surface or backdrop widen their
    // clip by the rigid-snap margin so kept damage covers snapped edges.
    let isolated_surface = matches!(kind, DrawnKind::Composite | DrawnKind::IsolatedInPlace);
    if !shadows.is_empty() {
        shown.write_unclipped_reach(record, area_kind, (reach, own), origin);
    } else if !isolated_surface
        && (shown.is_clipped() || own_clip.is_some())
        && (layer.graphics_layer().backdrop_effect.is_some() || subtree_shifts_clip(layer))
    {
        let outer_clip = combine_clip(space.clip, context.visual_clip, space.origin);
        shown.write_snapped_clipped_reach(
            record,
            area_kind,
            (reach, own),
            origin,
            (outer_clip, own_clip),
        );
    } else if let Some(own_clip) = own_clip {
        shown.write_clipped_reach(record, area_kind, (reach, own), origin, own_clip);
    } else {
        shown.write_reach(record, area_kind, (reach, own), origin);
    }
}

// Where the rounded-rect shadows pushed from `from` on draw.
fn pushed_shadows(shadows: &[RRectShadowDraw], scale: f32) -> Reach {
    let mut reach = Reach::Empty;
    for shadow in shadows {
        if let Some(bounds) = rrect_shadow_bounds(shadow, scale) {
            reach = reach.union(Reach::Finite(bounds));
        }
    }
    reach
}

// Whether an isolated layer without 3D content or backdrop effects has no
// visible area within `clip`.
pub(super) fn isolated_clipped_away(
    visit: &Visit<'_>,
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
pub(super) fn clipped_away(child: &Visit<'_>, bounds: Rect, clip: Option<Rect>) -> bool {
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
