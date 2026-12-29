use cranpose_render_common::{
    graph::{DrawRunNode, TextPrimitiveNode},
    primitive_emit::resolve_clip,
    scene_store::{ItemRef, LayerEntry, LayerRef, OwnedLeaf, Reach},
};
use cranpose_ui_graphics::{
    DrawPrimitive, GraphicsLayer, LayerShape, Point, RecordLane, Rect, RenderEffect,
    RoundedCornerShape, ShadowPrimitive, expand_rect, is_liquid_glass_content_mask,
    primitive_coverage_rect,
};

use super::{AFFINE_TOLERANCE, RasterScale, placed_translation};
use crate::{pipeline::layer_casts_shadow, scene::LayerRoundedClip};

#[inline]
pub(super) fn rounded_clip_for_layer(
    layer: LayerRef<'_>,
    graphics_layer: &GraphicsLayer,
) -> Option<LayerRoundedClip> {
    match graphics_layer.shape {
        LayerShape::Rounded(shape) if graphics_layer.clip => rounded_clip_of(layer, &shape),
        _ => None,
    }
}

#[inline(never)]
fn rounded_clip_of(layer: LayerRef<'_>, shape: &RoundedCornerShape) -> Option<LayerRoundedClip> {
    let bounds = layer.local_bounds();
    let radii = shape.resolve(bounds.width, bounds.height);
    let radii = [
        radii.top_left,
        radii.top_right,
        radii.bottom_left,
        radii.bottom_right,
    ];
    if radii.iter().all(|radius| *radius <= f32::EPSILON) {
        return None;
    }
    Some(LayerRoundedClip {
        rect: bounds,
        radii,
    })
}

/// The four corner squares of a rounded rect are the only places a rounded
/// clip differs from its rect clip. Content whose coverage stays inside the
/// corner circles there is clipped identically by both.
pub(super) struct RoundedClipCorners {
    rect: Rect,
    radii: [f32; 4],
    // The columns and the rows that no corner square touches: the first and the
    // last coordinate of each.
    clear_columns: [f32; 2],
    clear_rows: [f32; 2],
    raster_scale: RasterScale,
    aa_margin: f32,
}

impl RoundedClipCorners {
    pub(super) fn of(clip: LayerRoundedClip, raster_scale: RasterScale) -> Self {
        let rect = clip.rect;
        let [top_left, top_right, bottom_left, bottom_right] = clip.radii;
        Self {
            rect,
            radii: clip.radii,
            clear_columns: [
                rect.x + top_left.max(bottom_left),
                rect.x + rect.width - top_right.max(bottom_right),
            ],
            clear_rows: [
                rect.y + top_left.max(top_right),
                rect.y + rect.height - bottom_left.max(bottom_right),
            ],
            raster_scale,
            aa_margin: raster_scale.aa_margin(),
        }
    }

    /// Whether `region` lies inside the rounded rect: for every corner square
    /// it enters, its point farthest from that corner's circle centre is still
    /// within the circle.
    pub(super) fn admits(&self, region: Rect) -> bool {
        // A background fills its layer: the first corner turns it away.
        if self.radii[0] > 0.0
            && region.x <= self.rect.x
            && region.y <= self.rect.y
            && region.x + region.width > self.rect.x
            && region.y + region.height > self.rect.y
        {
            return false;
        }
        let clears = |low: f32, size: f32, [first, last]: [f32; 2]| {
            size.is_finite() && low >= first && low + size <= last
        };
        // Most content sits between the corners of one side or the other.
        (clears(region.x, region.width, self.clear_columns)
            && region.y.is_finite()
            && region.height.is_finite())
            || (clears(region.y, region.height, self.clear_rows)
                && region.x.is_finite()
                && region.width.is_finite())
            || self.admits_near_corners(region)
    }

    #[inline(never)]
    fn admits_near_corners(&self, region: Rect) -> bool {
        if ![region.x, region.y, region.width, region.height]
            .into_iter()
            .all(f32::is_finite)
        {
            return false;
        }
        let Rect {
            x,
            y,
            width,
            height,
        } = self.rect;
        let right = x + width;
        let bottom = y + height;
        let corners = [
            (self.radii[0], x, y, 1.0, 1.0),
            (self.radii[1], right, y, -1.0, 1.0),
            (self.radii[2], x, bottom, 1.0, -1.0),
            (self.radii[3], right, bottom, -1.0, -1.0),
        ];
        let region_right = region.x + region.width;
        let region_bottom = region.y + region.height;
        for (radius, corner_x, corner_y, sign_x, sign_y) in corners {
            if radius <= 0.0 {
                continue;
            }
            let square_left = corner_x.min(corner_x + sign_x * radius);
            let square_right = corner_x.max(corner_x + sign_x * radius);
            let square_top = corner_y.min(corner_y + sign_y * radius);
            let square_bottom = corner_y.max(corner_y + sign_y * radius);
            let overlap_left = region.x.max(square_left);
            let overlap_right = region_right.min(square_right);
            let overlap_top = region.y.max(square_top);
            let overlap_bottom = region_bottom.min(square_bottom);
            if overlap_left >= overlap_right || overlap_top >= overlap_bottom {
                continue;
            }
            let centre_x = corner_x + sign_x * radius;
            let centre_y = corner_y + sign_y * radius;
            let farthest_x = if sign_x > 0.0 {
                overlap_left
            } else {
                overlap_right
            };
            let farthest_y = if sign_y > 0.0 {
                overlap_top
            } else {
                overlap_bottom
            };
            let dx = farthest_x - centre_x;
            let dy = farthest_y - centre_y;
            if dx * dx + dy * dy > radius * radius {
                return false;
            }
        }
        true
    }
}

// What cuts the content of a layer at the corners of its rounded clip.
pub(super) enum CornerCut {
    // The content stays clear of the corners.
    Nothing,
    // The shapes, each rounded at this radius.
    Shapes(f32),
    // A mask over the layer's surface.
    Mask,
}

pub(super) fn corner_cut(
    layer: LayerRef<'_>,
    clip: LayerRoundedClip,
    raster_scale: RasterScale,
) -> CornerCut {
    let corners = RoundedClipCorners::of(clip, raster_scale);
    if layer_admits_corners(layer, Point::default(), None, &corners) {
        return CornerCut::Nothing;
    }
    content_takes_rounded_clip(layer, &corners).map_or(CornerCut::Mask, CornerCut::Shapes)
}

fn layer_admits_corners(
    layer: LayerRef<'_>,
    offset: Point,
    clip: Option<Rect>,
    corners: &RoundedClipCorners,
) -> bool {
    let inherited_clip = resolve_clip(
        clip,
        layer
            .visual_clip_rect()
            .map(|rect| rect.translate(offset.x, offset.y)),
    );
    nodes_admit_corners(layer, offset, inherited_clip, corners)
}

fn nodes_admit_corners(
    layer: LayerRef<'_>,
    offset: Point,
    inherited_clip: Option<Rect>,
    corners: &RoundedClipCorners,
) -> bool {
    if !layer.has_owned_leaves() {
        return layer
            .items()
            .all(|child| node_admits_corners(child, offset, inherited_clip, corners));
    }
    let content_offset = layer.content_offset();
    let owned_base = Point::new(offset.x + content_offset.x, offset.y + content_offset.y);
    layer.entries().all(|entry| match entry {
        LayerEntry::Item(child) => node_admits_corners(child, offset, inherited_clip, corners),
        LayerEntry::OwnedLeaf(leaf) => {
            owned_leaf_stays_clear(leaf, owned_base, corners) || {
                let origin = leaf.origin();
                let leaf_offset = Point::new(owned_base.x + origin.x, owned_base.y + origin.y);
                layer
                    .items_in(leaf.item_range())
                    .all(|child| node_admits_corners(child, leaf_offset, inherited_clip, corners))
            }
        }
    })
}

// Whether what a node placed at `offset` draws into `rect`, its own space,
// within its clip and the inherited one, stays clear of the corners.
fn drawn_stays_clear(
    rect: Rect,
    clip: Option<Rect>,
    (offset, inherited_clip): (Point, Option<Rect>),
    corners: &RoundedClipCorners,
) -> bool {
    let rect = rect.translate(offset.x, offset.y);
    let clip = resolve_clip(
        inherited_clip,
        clip.map(|clip| clip.translate(offset.x, offset.y)),
    );
    let visible = match clip {
        Some(clip) => rect.intersect(clip),
        None => Some(rect),
    };
    visible.is_none_or(|visible| corners.admits(expand_rect(visible, corners.aa_margin)))
}

fn node_admits_corners(
    node: ItemRef<'_>,
    offset: Point,
    inherited_clip: Option<Rect>,
    corners: &RoundedClipCorners,
) -> bool {
    let check = |rect, primitive_clip| {
        drawn_stays_clear(rect, primitive_clip, (offset, inherited_clip), corners)
    };
    match node {
        ItemRef::Draw(draw) => {
            primitive_stays_clear(&draw.primitive, corners.raster_scale, |rect| {
                check(rect, draw.clip)
            })
        }
        ItemRef::Text(text) => text_stays_clear(text, corners, |rect| check(rect, None)),
        ItemRef::Run(run) => {
            run.coverage_rects().all(|rect| check(rect, None))
                && (!run.summary.has_shadow
                    || run_others_stay_clear(run, corners.raster_scale, |rect| check(rect, None)))
        }
        ItemRef::Shape(shape) => shape.coverage().is_none_or(|rect| check(rect, None)),
        ItemRef::Layer(child) => {
            if child.graphics_layer().shadow_elevation > 0.0 {
                return false;
            }
            let Some(translation) = placed_translation(child.placement()) else {
                return child_stays_clear(child, offset, corners);
            };
            // A child whose bounds stay clear holds content that stays clear.
            let clear = child_stays_clear(child, offset, corners);
            if clear || child.needs_surface() {
                return clear;
            }
            let child_offset = Point::new(offset.x + translation.x, offset.y + translation.y);
            layer_admits_corners(child, child_offset, inherited_clip, corners)
        }
        ItemRef::Leaf(inline) => {
            let origin = inline.origin();
            inline_stays_clear(inline, offset, corners)
                || nodes_admit_corners(
                    inline,
                    Point::new(offset.x + origin.x, offset.y + origin.y),
                    inherited_clip,
                    corners,
                )
        }
    }
}

/// The radius a layer whose rounded clip cuts into its content draws in
/// place with, its records taking the clip's coverage as its surface's
/// composite would: a uniform one, with nothing in the corners but shapes
/// and images drawn straight under that clip. Text, shadows, layers that
/// composite and anything under a clip of its own stay out of the corners,
/// which the rect clip alone then leaves whole.
fn content_takes_rounded_clip(layer: LayerRef<'_>, corners: &RoundedClipCorners) -> Option<f32> {
    let radius = corners.radii[0];
    let uniform = corners
        .radii
        .iter()
        .all(|corner| (corner - radius).abs() <= AFFINE_TOLERANCE);
    (uniform
        && layer.visual_clip_rect() == Some(corners.rect)
        && nodes_take_corners(layer, Point::default(), corners))
    .then_some(radius)
}

fn nodes_take_corners(layer: LayerRef<'_>, offset: Point, corners: &RoundedClipCorners) -> bool {
    if !layer.has_owned_leaves() {
        return layer
            .items()
            .all(|node| node_takes_corners(node, offset, corners));
    }
    let content_offset = layer.content_offset();
    let owned_base = Point::new(offset.x + content_offset.x, offset.y + content_offset.y);
    layer.entries().all(|entry| match entry {
        LayerEntry::OwnedLeaf(leaf) => {
            owned_leaf_stays_clear(leaf, owned_base, corners) || {
                let origin = leaf.origin();
                let leaf_offset = Point::new(owned_base.x + origin.x, owned_base.y + origin.y);
                layer
                    .items_in(leaf.item_range())
                    .all(|node| node_takes_corners(node, leaf_offset, corners))
            }
        }
        LayerEntry::Item(node) => node_takes_corners(node, offset, corners),
    })
}

fn node_takes_corners(node: ItemRef<'_>, offset: Point, corners: &RoundedClipCorners) -> bool {
    match node {
        ItemRef::Draw(draw) if draw.clip.is_none() && takes_rounded_clip(&draw.primitive) => true,
        ItemRef::Draw(draw) => {
            primitive_stays_clear(&draw.primitive, corners.raster_scale, |rect| {
                stays_clear(rect, offset, corners)
            })
        }
        ItemRef::Text(text) => {
            text_stays_clear(text, corners, |rect| stays_clear(rect, offset, corners))
        }
        ItemRef::Run(run) => run_takes_corners(run, offset, corners),
        // Shapes take the rounded clip on the GPU.
        ItemRef::Shape(_) => true,
        ItemRef::Layer(child) => child_takes_corners(child, offset, corners),
        ItemRef::Leaf(inline) => {
            let origin = inline.origin();
            inline_stays_clear(inline, offset, corners)
                || nodes_take_corners(
                    inline,
                    Point::new(offset.x + origin.x, offset.y + origin.y),
                    corners,
                )
        }
    }
}

fn owned_leaf_stays_clear(leaf: OwnedLeaf, offset: Point, corners: &RoundedClipCorners) -> bool {
    let origin = leaf.origin();
    stays_clear(
        expand_rect(
            leaf.node_rect(),
            cranpose_render_common::graph::CONTAINED_DRAW_SLACK,
        )
        .translate(origin.x, origin.y),
        offset,
        corners,
    ) && leaf.draws_within_bounds()
}

fn child_takes_corners(child: LayerRef<'_>, offset: Point, corners: &RoundedClipCorners) -> bool {
    // A child whose bounds stay clear holds content that stays clear.
    if child_stays_clear(child, offset, corners) {
        return true;
    }
    let graphics = child.graphics_layer();
    let plain = child.visual_clip_rect().is_none()
        && rounded_clip_for_layer(child, graphics).is_none()
        && graphics.shadow_elevation <= 0.0
        && !child.needs_surface();
    match placed_translation(child.placement()) {
        Some(translation) if plain => nodes_take_corners(
            child,
            Point::new(offset.x + translation.x, offset.y + translation.y),
            corners,
        ),
        _ => false,
    }
}

// Whether everything `inline`, a node drawn in the layer at `offset`, puts
// down stays clear of the corners: its rect does, and it draws within it.
fn inline_stays_clear(inline: LayerRef<'_>, offset: Point, corners: &RoundedClipCorners) -> bool {
    let origin = inline.origin();
    stays_clear(
        expand_rect(
            inline.node_rect(),
            cranpose_render_common::graph::CONTAINED_DRAW_SLACK,
        )
        .translate(origin.x, origin.y),
        offset,
        corners,
    ) && inline.draws_within_bounds()
}

fn empty_child_support(child: LayerRef<'_>, graphics: &GraphicsLayer) -> Option<Option<Rect>> {
    if child.items().next().is_some() || layer_casts_shadow(graphics) {
        return None;
    }
    let effect = graphics.render_effect.as_ref().filter(|effect| {
        !matches!(effect, RenderEffect::Shader { shader } if is_liquid_glass_content_mask(shader))
    });
    let backdrop = graphics.backdrop_effect.as_ref();
    match (effect, backdrop) {
        (None, None) => Some(None),
        (None, Some(effect)) | (Some(effect), None) => effect.output_support().map(Some),
        (Some(_), Some(_)) => None,
    }
}

fn child_stays_clear(child: LayerRef<'_>, offset: Point, corners: &RoundedClipCorners) -> bool {
    let graphics = child.graphics_layer();
    graphics.shadow_elevation <= 0.0 && bounds_stay_clear((child, graphics), offset, corners)
}

// Whether the bounds of `child`, grown by what it may draw past them, stay
// clear of the corners.
fn bounds_stay_clear(
    (child, graphics): (LayerRef<'_>, &GraphicsLayer),
    offset: Point,
    corners: &RoundedClipCorners,
) -> bool {
    let slack = cranpose_render_common::graph::CONTAINED_DRAW_SLACK;
    let placement = child.placement();
    if let Some(support) = empty_child_support(child, graphics) {
        return support.is_none_or(|rect| {
            stays_clear(
                placement.bounds_for_rect(expand_rect(rect, slack)),
                offset,
                corners,
            )
        });
    }
    let effect = graphics.render_effect.as_ref();
    // A child cut to its bounds draws nothing past them but its effects. Its
    // own surface would move the cut with its snap.
    let cut = child.visual_clip_rect().is_some() && !child.needs_surface();
    let slack = if cut { 0.0 } else { slack };
    let padding = slack + effect.map_or(0.0, RenderEffect::output_padding);
    stays_clear(
        placement.bounds_for_rect(expand_rect(child.local_bounds(), padding)),
        offset,
        corners,
    ) && child.draws_within_bounds()
}

/// Whether a run's shapes and images may take the corners: the rest of its
/// other lane (text, shadows) stays out of them.
fn run_takes_corners(run: &DrawRunNode, offset: Point, corners: &RoundedClipCorners) -> bool {
    run_others_all(run, |primitive| {
        takes_rounded_clip(primitive)
            || primitive_stays_clear(primitive, corners.raster_scale, |rect| {
                stays_clear(rect, offset, corners)
            })
    })
}

fn run_others_stay_clear(
    run: &DrawRunNode,
    raster_scale: RasterScale,
    clear: impl Fn(Rect) -> bool,
) -> bool {
    run_others_all(run, |primitive| {
        primitive_stays_clear(primitive, raster_scale, &clear)
    })
}

/// Whether every primitive of the run's other lane is one `keeps`.
fn run_others_all(run: &DrawRunNode, keeps: impl Fn(&DrawPrimitive) -> bool) -> bool {
    let recording = &*run.recording;
    recording
        .segments_in(&run.segments)
        .all(|segment| match segment.lane {
            RecordLane::Shapes
            | RecordLane::Content
            | RecordLane::GroupStart
            | RecordLane::GroupEnd => true,
            RecordLane::Others => recording.others()[segment.range()].iter().all(&keeps),
        })
}

fn primitive_stays_clear(
    primitive: &DrawPrimitive,
    raster_scale: RasterScale,
    clear: impl Fn(Rect) -> bool,
) -> bool {
    reach_clear(primitive_reach(primitive, raster_scale), clear)
}

// Where `primitive` draws, a blurred shadow grown by its blur's reach at
// `raster_scale`: bounds that are missing or not finite may be anywhere.
fn primitive_reach(primitive: &DrawPrimitive, raster_scale: RasterScale) -> Reach {
    let mut primitive = primitive;
    while let DrawPrimitive::Blend {
        primitive: inner, ..
    } = primitive
    {
        primitive = inner;
    }
    let bounds = match primitive {
        DrawPrimitive::Shadow(ShadowPrimitive::Drop {
            shape, blur_radius, ..
        }) => {
            let reach = raster_scale.shadow_reach(*blur_radius);
            primitive_coverage_rect(shape).map(|rect| expand_rect(rect, reach))
        }
        DrawPrimitive::Shadow(ShadowPrimitive::Inner { clip_rect, .. }) => Some(*clip_rect),
        DrawPrimitive::Content => return Reach::Empty,
        _ => primitive_coverage_rect(primitive),
    };
    bounds
        .filter(|rect| {
            [rect.x, rect.y, rect.width, rect.height]
                .into_iter()
                .all(f32::is_finite)
        })
        .map_or(Reach::Unknown, Reach::Finite)
}

// Whether `reach` stays where `clear` accepts: nothing drawn does, and an
// unknown reach does not.
fn reach_clear(reach: Reach, clear: impl Fn(Rect) -> bool) -> bool {
    match reach {
        Reach::Empty => true,
        Reach::Finite(rect) => clear(rect),
        Reach::Unknown => false,
    }
}

// Whether `clear` takes what `text` draws: its draw bounds, or where they
// reach a corner, the box around its glyphs' outlines, grown by the pixels
// a glyph covers past it, which the layout finds only then.
fn text_stays_clear(
    text: &TextPrimitiveNode,
    corners: &RoundedClipCorners,
    clear: impl Fn(Rect) -> bool,
) -> bool {
    text.draw_bounds().is_some_and(&clear)
        || text
            .ink_bounds()
            .is_some_and(|ink| clear(expand_rect(ink, corners.raster_scale.glyph_pad())))
}

fn stays_clear(rect: Rect, offset: Point, corners: &RoundedClipCorners) -> bool {
    corners.admits(expand_rect(
        rect.translate(offset.x, offset.y),
        corners.aa_margin,
    ))
}

/// Whether a primitive takes a rounded clip's coverage in its own shader: a
/// shape record in the shape shader, or an image in the image shader.
fn takes_rounded_clip(primitive: &DrawPrimitive) -> bool {
    matches!(
        primitive,
        DrawPrimitive::Rect { .. }
            | DrawPrimitive::RoundRect { .. }
            | DrawPrimitive::Arc { .. }
            | DrawPrimitive::Line { .. }
            | DrawPrimitive::Trapezoid { .. }
            | DrawPrimitive::Image { .. }
    )
}
