use std::sync::Arc;

use cranpose_ui_graphics::{ArcGeometry, Brush, CornerRadii, Rect, TAU};

use crate::{
    draw::{
        ClipBounds, RenderItem, ShapeCoverage, blur::blur_sample_bounds, clip_rect_to_window,
        place_shape,
    },
    frame::shift_item,
    scene::{BackdropBlurDraw, DrawShape, ImageDraw, Outline, RasterScene, ShadowDraw, TextDraw},
    scene_item::ItemRef,
    shift::Shift,
};

const MAX_AREAS: usize = 8;

fn same_shape(old: &DrawShape, new: &DrawShape) -> bool {
    let DrawShape {
        rect,
        snap_anchor,
        snap_to_pixel_grid,
        brush,
        outline,
        clip,
        blend_mode,
    } = old;
    *rect == new.rect
        && *snap_anchor == new.snap_anchor
        && *snap_to_pixel_grid == new.snap_to_pixel_grid
        && *brush == new.brush
        && *outline == new.outline
        && *clip == new.clip
        && *blend_mode == new.blend_mode
}

/// Whether `shape` fills its rect with one colour: no stroke, arc, line or
/// slice.
fn solid_fill(shape: &DrawShape) -> bool {
    matches!(shape.brush, Brush::Solid(_)) && matches!(shape.outline, Outline::Fill(_))
}

// The placed rects of `old` and `new` and their corners when both are one
// solid fill that differs only in where it lies, with the same corners,
// and the rect `new` reaches, before the window cuts it.
fn moved_fill(old: &DrawShape, new: &DrawShape) -> Option<(Rect, Rect, CornerRadii, Rect)> {
    let DrawShape {
        rect: _,
        snap_anchor: _,
        snap_to_pixel_grid,
        brush,
        outline,
        clip,
        blend_mode,
    } = old;
    let alike = solid_fill(old)
        && solid_fill(new)
        && *snap_to_pixel_grid == new.snap_to_pixel_grid
        && *brush == new.brush
        && *outline == new.outline
        && *clip == new.clip
        && *blend_mode == new.blend_mode;
    if !alike {
        return None;
    }
    let placed = place_shape(new)?;
    let (
        ShapeCoverage::Fill {
            rect: a,
            radii: old_radii,
        },
        ShapeCoverage::Fill {
            rect: b,
            radii: new_radii,
        },
    ) = (place_shape(old)?.coverage, placed.coverage)
    else {
        return None;
    };
    // A fill reaches its own rect.
    (old_radii == new_radii).then(|| (a, b, old_radii.unwrap_or_default(), placed.rect))
}

/// A strip along each edge that moved from `a` to `b`, from its old to its
/// new place and in by that side's corner radius, across both rects.
fn edge_strips(a: Rect, b: Rect, radii: CornerRadii) -> [Option<Rect>; 4] {
    let (a_right, b_right) = (a.x + a.width, b.x + b.width);
    let (a_bottom, b_bottom) = (a.y + a.height, b.y + b.height);
    let (left, right) = (a.x.min(b.x), a_right.max(b_right));
    let (top, bottom) = (a.y.min(b.y), a_bottom.max(b_bottom));
    let strip = |x: f32, to_x: f32, y: f32, to_y: f32| Rect {
        x,
        y,
        width: to_x - x,
        height: to_y - y,
    };
    let left_reach = radii.top_left.max(radii.bottom_left);
    let right_reach = radii.top_right.max(radii.bottom_right);
    let top_reach = radii.top_left.max(radii.top_right);
    let bottom_reach = radii.bottom_left.max(radii.bottom_right);
    [
        (a.x != b.x).then(|| strip(left, a.x.max(b.x) + left_reach, top, bottom)),
        (a_right != b_right).then(|| strip(a_right.min(b_right) - right_reach, right, top, bottom)),
        (a.y != b.y).then(|| strip(left, right, top, a.y.max(b.y) + top_reach)),
        (a_bottom != b_bottom)
            .then(|| strip(left, right, a_bottom.min(b_bottom) - bottom_reach, bottom)),
    ]
}

// Adds the areas where `new` can draw other pixels than `old` when both are
// one solid fill that differs only in where it lies, with the same corners:
// the strips along its moved edges. Away from them each pixel lies inside
// or outside both fills alike. Returns where `new` reaches in `window`.
// `None`, with nothing added, for any other pair.
fn add_moved_fill_areas(
    old: &DrawShape,
    new: &DrawShape,
    window: ClipBounds,
    areas: &mut Vec<ClipBounds>,
) -> Option<Option<ClipBounds>> {
    let (a, b, radii, reach) = moved_fill(old, new)?;
    for strip in edge_strips(a, b, radii).into_iter().flatten() {
        if let Some(area) = clip_rect_to_window(strip, old.clip, window) {
            add_area(areas, area);
        }
    }
    Some(clip_rect_to_window(reach, new.clip, window))
}

// The sweeps of `old` and `new`, the shorter first, when both are one arc
// that differs only in its sweep.
fn swept_sweeps(old: &DrawShape, new: &DrawShape) -> Option<(f32, f32)> {
    let DrawShape {
        rect,
        snap_anchor,
        snap_to_pixel_grid,
        brush,
        outline,
        clip,
        blend_mode,
    } = old;
    let (Outline::Arc(a), Outline::Arc(b)) = (*outline, new.outline) else {
        return None;
    };
    // A whole turn has no end of its own: it starts at angle zero.
    let partial = |arc: ArcGeometry| !arc.is_degenerate() && arc.sweep_angle < TAU;
    // An arc's rect is its bounds, which move with its sweep, and only a
    // gradient reads it.
    let alike = (*rect == new.rect || matches!(brush, Brush::Solid(_)))
        && *snap_anchor == new.snap_anchor
        && *snap_to_pixel_grid == new.snap_to_pixel_grid
        && *brush == new.brush
        && *clip == new.clip
        && *blend_mode == new.blend_mode
        && partial(a)
        && partial(b)
        && ArcGeometry {
            sweep_angle: b.sweep_angle,
            ..a
        } == b;
    alike.then_some(if a.sweep_angle < b.sweep_angle {
        (a.sweep_angle, b.sweep_angle)
    } else {
        (b.sweep_angle, a.sweep_angle)
    })
}

// Adds the area where `new` can draw other pixels than `old` when both are
// one arc that differs only in its sweep: around the part between their
// ends, caps included. Away from it a point lies inside or outside both
// sweeps alike, and its coverage reads only the end it lies near. Returns
// false and adds nothing for any other pair. Out of line: arcs that sweep
// are rare beside fills that move.
#[inline(never)]
fn add_swept_arc_areas(
    old: &DrawShape,
    new: &DrawShape,
    window: ClipBounds,
    areas: &mut Vec<ClipBounds>,
) -> bool {
    let Some((shorter, longer)) = swept_sweeps(old, new) else {
        return false;
    };
    if let Some(placed) = place_shape(old)
        && let ShapeCoverage::Arc(arc) = placed.coverage
    {
        let between = ShapeCoverage::Arc(ArcGeometry {
            start_angle: arc.start_angle + shorter,
            sweep_angle: longer - shorter,
            ..arc
        });
        if let Some(area) = clip_rect_to_window(between.reach(placed.rect), old.clip, window) {
            add_area(areas, area);
        }
    }
    true
}

fn same_text(old: &TextDraw, new: &TextDraw) -> bool {
    let TextDraw {
        rect,
        snap_anchor,
        text,
        layout,
        ink,
        color,
        layer_paint,
        text_style,
        scale,
        clip,
    } = old;
    *rect == new.rect
        && *snap_anchor == new.snap_anchor
        && (Arc::ptr_eq(text, &new.text) || **text == *new.text)
        && *layout == new.layout
        && *ink == new.ink
        && (Arc::ptr_eq(text_style, &new.text_style) || **text_style == *new.text_style)
        && *color == new.color
        && *layer_paint == new.layer_paint
        && scale.to_bits() == new.scale.to_bits()
        && *clip == new.clip
}

fn same_image(old: &ImageDraw, new: &ImageDraw) -> bool {
    let ImageDraw {
        rect,
        snap_anchor,
        image,
        alpha,
        color_filter,
        sampling,
        clip,
        blend_mode,
        src_rect,
        transform,
    } = old;
    *rect == new.rect
        && *transform == new.transform
        && *snap_anchor == new.snap_anchor
        && *image == new.image
        && *alpha == new.alpha
        && *color_filter == new.color_filter
        && *sampling == new.sampling
        && *clip == new.clip
        && *blend_mode == new.blend_mode
        && *src_rect == new.src_rect
}

fn same_shadow(old: &ShadowDraw, new: &ShadowDraw) -> bool {
    let ShadowDraw {
        shadow,
        snap_anchor,
        color,
        clip,
    } = old;
    *shadow == new.shadow
        && *snap_anchor == new.snap_anchor
        && *color == new.color
        && *clip == new.clip
}

fn same_backdrop_blur(old: &BackdropBlurDraw, new: &BackdropBlurDraw) -> bool {
    let BackdropBlurDraw {
        rect,
        snap_anchor,
        radii,
        clip,
        radius_x,
        radius_y,
    } = old;
    *rect == new.rect
        && *snap_anchor == new.snap_anchor
        && *radii == new.radii
        && *clip == new.clip
        && radius_x.to_bits() == new.radius_x.to_bits()
        && radius_y.to_bits() == new.radius_y.to_bits()
}

fn same_item(old: ItemRef<'_>, new: ItemRef<'_>) -> bool {
    match (old, new) {
        (ItemRef::Shape(old), ItemRef::Shape(new)) => same_shape(old, new),
        (ItemRef::Text(old), ItemRef::Text(new)) => same_text(old, new),
        (ItemRef::Image(old), ItemRef::Image(new)) => same_image(old, new),
        (ItemRef::Shadow(old), ItemRef::Shadow(new)) => same_shadow(old, new),
        (ItemRef::BackdropBlur(old), ItemRef::BackdropBlur(new)) => same_backdrop_blur(old, new),
        _ => false,
    }
}

// Whether the change of a pair narrowed to the areas its moved edges or
// its swept ends reach.
enum Narrowing {
    // It did not: the pair is no moved fill and no swept arc.
    Not,
    // A swept arc: where its new item reaches is still to be worked out.
    Swept,
    // A moved fill, whose new item reaches `.0` in the window.
    Moved(Option<ClipBounds>),
}

// Adds the areas a moved fill or a swept arc changes, when `old` and `new`
// are such a pair.
fn add_narrowed_areas(
    old: ItemRef<'_>,
    new: ItemRef<'_>,
    window: ClipBounds,
    areas: &mut Vec<ClipBounds>,
) -> Narrowing {
    let (ItemRef::Shape(old), ItemRef::Shape(new)) = (old, new) else {
        return Narrowing::Not;
    };
    if let Some(reach) = add_moved_fill_areas(old, new, window, areas) {
        Narrowing::Moved(reach)
    } else if add_swept_arc_areas(old, new, window, areas) {
        Narrowing::Swept
    } else {
        Narrowing::Not
    }
}

// Where the old item of a pair reached in the window.
pub(crate) enum ItemReach<'a> {
    // Not held in the scene's reach list: it is worked out.
    Unknown,
    // Held, and kept as it is.
    Kept(Option<ClipBounds>),
    // Held, and the new item's reach takes its place.
    Replaced(&'a mut Option<ClipBounds>),
}

// Whether a rewritten item draws the same as the old one in its slot.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PairChange {
    Same,
    Different,
}

// Adds to `areas` where `new`, which takes the place of `old` in one draw
// order, draws differently. An item drawn as its pair was reaches where its
// pair did.
pub(crate) fn add_changed_pair(
    old: ItemRef<'_>,
    new: ItemRef<'_>,
    reach: ItemReach<'_>,
    window: &ClipBounds,
    areas: &mut Vec<ClipBounds>,
) -> PairChange {
    if same_item(old, new) {
        return PairChange::Same;
    }
    let window = *window;
    // A moved fill and a swept arc add only the areas their change reaches.
    let narrowing = add_narrowed_areas(old, new, window, areas);
    let narrowed = !matches!(narrowing, Narrowing::Not);
    if narrowed && !matches!(reach, ItemReach::Replaced(_)) {
        return PairChange::Different;
    }
    if !narrowed {
        let old_bounds = match &reach {
            ItemReach::Unknown => old.bounds(window),
            ItemReach::Kept(held) => *held,
            ItemReach::Replaced(held) => **held,
        };
        if let Some(area) = old_bounds {
            add_area(areas, area);
        }
    }
    // A moved fill placed its new item already.
    let new_bounds = match narrowing {
        Narrowing::Moved(reach) => reach,
        Narrowing::Not | Narrowing::Swept => new.bounds(window),
    };
    if !narrowed && let Some(area) = new_bounds {
        add_area(areas, area);
    }
    if let ItemReach::Replaced(held) = reach {
        *held = new_bounds;
    }
    PairChange::Different
}

// Moves `item` of `scene` by `shift`, a move of its frame, and adds to
// `areas` where it draws differently, as `add_changed_pair` does for an item
// that took another's place; `held` says where it reached.
#[inline(never)]
pub(crate) fn move_item(
    scene: &mut RasterScene,
    item: RenderItem,
    shift: Shift,
    held: ItemReach<'_>,
    window: ClipBounds,
    areas: &mut Vec<ClipBounds>,
) {
    // A solid fill that moves narrows to the strips along its moved edges.
    let fill = match item {
        RenderItem::Shape(at) if solid_fill(&scene.shapes[at]) => place_shape(&scene.shapes[at])
            .and_then(|placed| match placed.coverage {
                ShapeCoverage::Fill { rect, radii } => Some((rect, radii)),
                _ => None,
            }),
        _ => None,
    };
    let old_bounds = match &held {
        ItemReach::Unknown => scene.item_bounds(item, window),
        ItemReach::Kept(held) => *held,
        ItemReach::Replaced(held) => **held,
    };
    shift_item(scene, item, shift);
    let narrowed = match (fill, item) {
        (Some((a, radii)), RenderItem::Shape(at)) => {
            let draw = &scene.shapes[at];
            place_shape(draw).and_then(|placed| {
                let ShapeCoverage::Fill { rect: b, .. } = placed.coverage else {
                    return None;
                };
                let strips = edge_strips(a, b, radii.unwrap_or_default());
                for strip in strips.into_iter().flatten() {
                    if let Some(area) = clip_rect_to_window(strip, draw.clip, window) {
                        add_area(areas, area);
                    }
                }
                Some(clip_rect_to_window(placed.rect, draw.clip, window))
            })
        }
        _ => None,
    };
    let new_bounds = narrowed.unwrap_or_else(|| scene.item_bounds(item, window));
    if narrowed.is_none() {
        for area in [old_bounds, new_bounds].into_iter().flatten() {
            add_area(areas, area);
        }
    }
    if let ItemReach::Replaced(held) = held {
        *held = new_bounds;
    }
}

fn union(a: ClipBounds, b: ClipBounds) -> ClipBounds {
    ClipBounds {
        min_x: a.min_x.min(b.min_x),
        min_y: a.min_y.min(b.min_y),
        max_x: a.max_x.max(b.max_x),
        max_y: a.max_y.max(b.max_y),
    }
}

fn touch(a: ClipBounds, b: ClipBounds) -> bool {
    a.min_x <= b.max_x && b.min_x <= a.max_x && a.min_y <= b.max_y && b.min_y <= a.max_y
}

fn add_area(areas: &mut Vec<ClipBounds>, mut area: ClipBounds) {
    // No two areas the list holds touch, so an area inside the last one
    // touches no other: the loop would take the last one out and put it
    // back as it was.
    if areas.last().is_some_and(|last| last.holds(area)) {
        return;
    }
    while let Some(index) = areas.iter().position(|other| touch(*other, area)) {
        area = union(areas.swap_remove(index), area);
    }
    areas.push(area);
}

/// How many items `old` and `new` share at their start and at their end.
/// The runs `new` copied in place from `old` are equal without a comparison.
fn common_ends(old: &RasterScene, new: &RasterScene) -> (usize, usize) {
    let (old_items, new_items) = (&old.order, &new.order);
    let shared = old_items.len().min(new_items.len());
    let mut start = 0;
    let mut runs = new.kept.iter().peekable();
    while start < shared {
        if let Some(run) = runs.next_if(|run| run.start <= start) {
            start = start.max(run.end.min(shared));
            continue;
        }
        if !same_item(old.item(old_items[start]), new.item(new_items[start])) {
            break;
        }
        start += 1;
    }
    let rest = shared - start;
    // A run copied in place after the change keeps its index only where
    // both scenes hold as many items.
    let same_length = old_items.len() == new_items.len();
    let mut end = 0;
    let mut runs = new.kept.iter().rev().peekable();
    while end < rest {
        let index = new_items.len() - 1 - end;
        if same_length && let Some(run) = runs.next_if(|run| run.end > index) {
            if run.start <= index {
                end = (new_items.len() - run.start).min(rest);
            }
            continue;
        }
        if !same_item(
            old.item(old_items[old_items.len() - 1 - end]),
            new.item(new_items[index]),
        ) {
            break;
        }
        end += 1;
    }
    (start, end)
}

pub(crate) fn changed_areas(
    old: &RasterScene,
    old_reach: &[Option<ClipBounds>],
    new: &RasterScene,
    window: ClipBounds,
    areas: &mut Vec<ClipBounds>,
) {
    areas.clear();
    let old_items = &old.order;
    let new_items = &new.order;
    let (common_start, common_end) = common_ends(old, new);
    let changed = common_start..old_items.len() - common_end;
    let reach = old_reach
        .get(changed.clone())
        .filter(|_| old_reach.len() == old_items.len());
    add_changed_runs(
        (old, &old_items[changed]),
        (new, &new_items[common_start..new_items.len() - common_end]),
        reach,
        window,
        areas,
    );
    merge_areas(areas);
    expand_for_backdrop_blurs(new, window, areas);
}

// Expands any damaged area overlapping a backdrop blur's expanded source read
// bounds to hold the full source region, repeating to a fixed point so chained
// overlapping blurs redraw without edge seams.
#[inline]
pub(crate) fn expand_for_backdrop_blurs(
    scene: &RasterScene,
    window: ClipBounds,
    areas: &mut Vec<ClipBounds>,
) {
    if !scene.backdrop_blurs.is_empty() && !areas.is_empty() {
        expand_for_backdrop_blurs_slow(scene, window, areas);
    }
}

#[cold]
#[inline(never)]
fn expand_for_backdrop_blurs_slow(
    scene: &RasterScene,
    window: ClipBounds,
    areas: &mut Vec<ClipBounds>,
) {
    loop {
        let mut expanded = false;
        for draw in &scene.backdrop_blurs {
            let Some((_, src)) = blur_sample_bounds(draw, window) else {
                continue;
            };
            if areas
                .iter()
                .any(|area| area.overlaps(src) && !area.holds(src))
            {
                add_area(areas, src);
                expanded = true;
            }
        }
        if !expanded {
            break;
        }
    }
}

// Adds to `areas` where the run `old.1` of the scene `old.0` and the run
// `new.1` of `new.0`, which take each other's place in one draw order, draw
// differently. Items paired in order draw in the same order in both scenes,
// so a pixel no changed pair and no unpaired item reaches keeps its colour.
// An item drawn as its pair was reaches where its pair did.
pub(crate) fn add_changed_runs(
    (old, old_items): (&RasterScene, &[RenderItem]),
    (new, new_items): (&RasterScene, &[RenderItem]),
    reach: Option<&[Option<ClipBounds>]>,
    window: ClipBounds,
    areas: &mut Vec<ClipBounds>,
) {
    let paired = old_items.len().min(new_items.len());
    for (index, (&old_item, &new_item)) in old_items.iter().zip(new_items).enumerate() {
        let held = reach.map_or(ItemReach::Unknown, |reach| ItemReach::Kept(reach[index]));
        add_changed_pair(old.item(old_item), new.item(new_item), held, &window, areas);
    }
    for (index, &item) in old_items.iter().enumerate().skip(paired) {
        let old_bounds = reach.map_or_else(|| old.item_bounds(item, window), |reach| reach[index]);
        if let Some(area) = old_bounds {
            add_area(areas, area);
        }
    }
    for &item in &new_items[paired..] {
        if let Some(area) = new.item_bounds(item, window) {
            add_area(areas, area);
        }
    }
}

fn pixels(area: ClipBounds) -> i64 {
    i64::from(area.max_x - area.min_x) * i64::from(area.max_y - area.min_y)
}

// Joins `areas` while they are too many to draw one by one, each time the
// two whose join takes in the fewest pixels that neither covers, so that
// changes far apart do not draw the still pixels between them again. Out
// of line: it runs once an update.
#[inline(never)]
pub(crate) fn merge_areas(areas: &mut Vec<ClipBounds>) {
    while areas.len() > MAX_AREAS {
        let mut cheapest = (0, 1, i64::MAX);
        for (first, &a) in areas.iter().enumerate() {
            for (second, &b) in areas.iter().enumerate().skip(first + 1) {
                let extra = pixels(union(a, b)) - pixels(a) - pixels(b);
                if extra < cheapest.2 {
                    cheapest = (first, second, extra);
                }
            }
        }
        let (first, second, _) = cheapest;
        let joined = union(areas.swap_remove(second), areas.swap_remove(first));
        add_area(areas, joined);
    }
}
