use std::sync::Arc;

use cranpose_core::{NodeId, SceneUpdate};
use cranpose_render_common::{
    graph::{CachePolicy, ProjectiveTransform},
    layer_composition::{content_alpha, layer_composite_params, paints_content},
    layer_shadow::ShadowLight,
    layer_transform::layer_uniform_scale,
    primitive_emit::resolve_clip,
    scene_store::{Item, ItemRef, LayerRef, OwnedLeaf},
    space::SeenDoor,
};
use cranpose_ui_graphics::{
    BlendMode, GraphicsLayer, Point, Rect,
    space::{Camera, Light, MeshSurface, Multisample},
};
use smallvec::SmallVec;

use crate::{
    frame::draws_nothing,
    pipeline::{layer_casts_shadow, push_isolated_layer_shadow, push_layer_shadow},
    scene::{ClipRounding, ContentContext, LayerRoundedClip, SnapAnchor, clip_holds},
    scenes::{FrameScenes, LayerIndex, SceneBank, SceneWriter, ShadowMark},
    target_state::Cull,
};

mod backdrop_space;
mod child_extras;
mod even_transform;
mod in_place;
mod isolated_rounding;
mod layer_motion;
mod owned_leaf;
mod painted;
mod push_content;
mod raster_scale;
mod retained;
mod rigid_snap;
mod rounded_clip_corners;
mod shown;
mod space_children;
mod walk_light;
use backdrop_space::{
    is_empty_opaque_resting_glass_graphics, push_backdrop_child, push_backdrop_layer,
    resting_glass_effects,
};
pub(crate) use child_extras::{ChildExtras, ExtrasIndex};
use even_transform::{AFFINE_TOLERANCE, placed_translation};
pub(crate) use even_transform::{direct_translation, similarity_scale, uniform_scale_translation};
use in_place::can_draw_in_place;
pub(crate) use in_place::in_place_content_scale;
use isolated_rounding::{isolated_rounding, rounded_content_key};
pub(crate) use layer_motion::LayerMotion;
use layer_motion::{HeldRaster, content_key, surface_cache_policy};
use owned_leaf::{
    LeafSnap, MANY_LEAVES, collect_inline, collect_near_leaves, collect_owned_leaf,
    collect_trailing_leaves,
};
use painted::{collect_painted, paint_key, surface_paint};
use push_content::{assign_shadow_anchor, push_content};
pub(crate) use push_content::{assign_snap_anchor_since, snap_mark};
use raster_scale::RasterScale;
use retained::try_collect_retained;
pub(crate) use retained::{RetainedCollect, RetainedSkip};
use rigid_snap::{
    ContentMotion, boundary_anchor, content_needs_rigid_snap, layer_has_pixel_sensitive_subtree,
    rigid_snap_anchor,
};
use rounded_clip_corners::{CornerCut, corner_cut, rounded_clip_for_layer};
use shown::{
    Drawn, ShownSpace, clipped_away, enter_shown_clip, hidden_child_result, isolated_clipped_away,
    leave_shown_clip, record_drawn, record_hidden, surface_space,
};
use space_children::collect_space_children;
use walk_light::WalkLight;

pub(crate) use crate::target_state::ShownSink;

/// An isolated child composited into its parent at `z_index`: its content is
/// rendered into its own texture, then drawn with `transform`, `alpha`,
/// `blend_mode` and the optional rounded mask. A child `in_place` can do
/// without the texture: its content can draw straight into its parent's pass
/// at its raster scale, under the turn and move its transform leaves.
pub(crate) struct ChildLayer {
    pub(crate) z_index: usize,
    pub(crate) node_id: Option<NodeId>,
    pub(crate) local_bounds: Rect,
    pub(crate) transform: ProjectiveTransform,
    pub(crate) clip: Option<Rect>,
    // The corner radii of the rounded mask, which rounds `local_bounds`.
    pub(crate) corner_radii: Option<[f32; 4]>,
    pub(crate) alpha: f32,
    pub(crate) blend_mode: BlendMode,
    pub(crate) snap_anchor: Option<SnapAnchor>,
    pub(crate) surface_scale: f32,
    pub(crate) content_hash: u64,
    pub(crate) cache_policy: CachePolicy,
    pub(crate) in_place: bool,
    // The layer of the frame's scenes that holds the child's content.
    pub(crate) content: LayerIndex,
    // Its effects and meshes in its bank, when it has any.
    pub(crate) extras: Option<ExtrasIndex>,
}

impl ChildLayer {
    pub(crate) fn rounded_clip(&self) -> Option<LayerRoundedClip> {
        self.corner_radii.map(|radii| LayerRoundedClip {
            rect: self.local_bounds,
            radii,
        })
    }
}

// The meshes of one layer, its owner first, in one allocation: the scene's pass holds them past
// the walk.
pub(crate) type MeshChildren = Arc<SmallVec<[MeshChild; 1]>>;

/// A scene the window shows, as the 3D pass of its surfaces draws it, all in
/// the space its eye stands in.
pub(crate) struct SceneDraw {
    pub(crate) camera: Camera,
    /// The light of the space the eye stands in.
    pub(crate) light: Option<Light>,
    /// The scene node's rect in the coordinates its parent's content is
    /// collected in. The camera looks through its middle.
    pub(crate) rect: Rect,
    /// What cuts the scene, in the same coordinates.
    pub(crate) clip: Option<Rect>,
    /// The spaces the eye sees: its own first, each before the spaces seen
    /// through it.
    pub(crate) seen: Vec<SeenDraw>,
    // The samples the scene's pass takes in each pixel.
    pub(crate) multisample: Multisample,
}

/// A space a scene's eye sees, as its pass draws it.
pub(crate) struct SeenDraw {
    /// The seen space whose doorway it shows through; `None` for the eye's
    /// own.
    pub(crate) through: Option<usize>,
    /// The space's light, in the eye's space.
    pub(crate) light: Option<Light>,
    /// The doorway it shows through; `None` for the eye's own space.
    pub(crate) door: Option<SeenDoor>,
}

/// A mesh surface the eye of a scene sees.
pub(crate) struct MeshChild {
    pub(crate) scene: Arc<SceneDraw>,
    /// The surface, its mesh placed in the space the eye stands in.
    pub(crate) surface: MeshSurface,
    /// The rect of the surface's content in its layer: the layer's bounds,
    /// which the mesh's texture coordinates span.
    pub(crate) content: Rect,
    /// The seen space the surface lies in, by its number in the scene's.
    pub(crate) seen: usize,
}

/// Where a walk stands at a layer. It is copied for every layer the walk
/// enters; what stays the same through a walk is in [`WalkSettings`], which
/// it borrows.
#[derive(Clone, Copy)]
struct WalkContext<'s> {
    offset: Point,
    visual_clip: Option<Rect>,
    /// The rounded clip `visual_clip` cuts from, whole.
    rounding: Option<ClipRounding>,
    snap_anchor: Option<SnapAnchor>,
    translated: bool,
    settings: &'s WalkSettings<'s>,
    // What a window's walk leaves out of the subtree; `None` when it walks
    // all of it.
    cull: Option<&'s Cull<'s>>,
}

/// What one walk keeps for every layer it collects in place. An isolated
/// layer's content is walked with settings of its own.
#[derive(Clone, Copy)]
struct WalkSettings<'s> {
    raster_scale: RasterScale,
    /// The window's shadow light, in the coordinates this walk collects in.
    light: &'s WalkLight<'s>,
    /// Whether an isolated ancestor decides its snapping by whether this
    /// walk finds text or an image. Only then does the walk look for them,
    /// in what it draws and in subtrees that draw nothing.
    wants_pixel_sensitive: bool,
    /// The graph's latest scene update, which tells an isolated layer whose
    /// content changes every frame from one a raster cache can keep.
    update: SceneUpdate,
    /// Whether the walk lies in a scene's space, whose scene collects the
    /// layers there that are scenes, surfaces or 3D transforms: the walk
    /// leaves them out.
    in_space: bool,
    // Where the walk lies in its root's space when it records how it draws
    // each record in place: a window's walk of its root does, and so does
    // the walk of a surface's content the surface composites in place.
    shown: Option<ShownSpace>,
    // The alpha and color filter that the layers above laid over all they draw
    // in place.
    paint: &'s GraphicsLayer,
    // `None` under a paint: a kept block does not know what paints it.
    retained: Option<RetainedCollect<'s>>,
}

// A record the walk visits, with what the walk reads of it more than once.
#[derive(Clone, Copy)]
struct Visit<'a> {
    layer: LayerRef<'a>,
    graphics: &'a GraphicsLayer,
    bounds: Rect,
}

impl<'a> Visit<'a> {
    #[expect(
        clippy::inline_always,
        reason = "the walk makes a visit of every record; out of line the gauntlet frame took 4.5 M more instructions"
    )]
    #[inline(always)]
    fn of(layer: LayerRef<'a>) -> Self {
        Self {
            layer,
            graphics: layer.graphics_layer(),
            bounds: layer.local_bounds(),
        }
    }

    #[expect(
        clippy::inline_always,
        reason = "the walk reads the clip of every record it visits; out of line the gauntlet frame took 2.5 M more instructions"
    )]
    #[inline(always)]
    fn visual_clip(&self) -> Option<Rect> {
        self.layer.visual_clip_of(self.graphics, self.bounds)
    }
}

#[derive(Clone, Copy)]
enum Placement {
    Direct(Point),
    /// Drawn in place under its own clip rounded at the radius, every
    /// shape in the clip's corners taking the clip's coverage.
    DirectRounded(Point, f32),
    Isolated,
}

fn child_placement(visit: &Visit<'_>, raster_scale: RasterScale) -> Placement {
    let layer = visit.layer;
    let Some(translation) = placed_translation(layer.placement()) else {
        return Placement::Isolated;
    };
    if layer.needs_surface_with(visit.graphics) {
        return Placement::Isolated;
    }
    if !layer.has_graphics_layer() || !visit.graphics.clip {
        return Placement::Direct(translation);
    }
    clipped_placement(visit, translation, raster_scale)
}

// Out of line: the walk places every layer, and few have a clip.
#[inline(never)]
fn clipped_placement(
    visit: &Visit<'_>,
    translation: Point,
    raster_scale: RasterScale,
) -> Placement {
    let Some(clip) = rounded_clip_for_layer(visit.layer, visit.graphics) else {
        return Placement::Direct(translation);
    };
    match corner_cut(visit.layer, clip, raster_scale) {
        CornerCut::Nothing => Placement::Direct(translation),
        CornerCut::Shapes(radius) => Placement::DirectRounded(translation, radius),
        CornerCut::Mask => Placement::Isolated,
    }
}

/// The rounding the layer's clip keeps: the one it entered with, while its
/// own clip, `layer_clip`, holds what is left of the rounded one. A clip
/// that cuts further is a rect nothing under it may round; what reaches
/// its corners kept the rounded layer on a surface.
fn rounding_within(layer_clip: Option<Rect>, context: &WalkContext<'_>) -> Option<ClipRounding> {
    let keeps = match (layer_clip, context.visual_clip) {
        (None, _) => true,
        (Some(own), Some(rounded)) => clip_holds(own, rounded),
        (Some(_), None) => false,
    };
    context.rounding.filter(|_| keeps)
}

pub(crate) fn collect_root(
    root: LayerRef<'_>,
    (update, shown): (SceneUpdate, Option<&mut ShownSink<'_>>),
    (cull, retained): (Option<&Cull<'_>>, Option<RetainedCollect<'_>>),
    motion: &mut LayerMotion,
    root_scale: f32,
    scenes: &mut FrameScenes,
) -> LayerIndex {
    let shown_space = shown.is_some().then_some(ShownSpace::ROOT);
    let window = root.local_bounds();
    let light = ShadowLight::for_window(window.width, window.height, 1.0, root_scale);
    let settings = WalkSettings {
        raster_scale: RasterScale::Exact(root_scale),
        light: &WalkLight::Window(light),
        wants_pixel_sensitive: false,
        update,
        in_space: false,
        shown: shown_space,
        paint: &GraphicsLayer::DEFAULT,
        retained,
    };
    let context = WalkContext {
        offset: Point::default(),
        visual_clip: None,
        rounding: None,
        snap_anchor: None,
        translated: false,
        settings: &settings,
        cull,
    };
    let mut out = scenes.open_root_with_shown(shown);
    let step = cull.map_or(Some(None), |cull| cull.step(root.store(), root.id()));
    if let Some(cull) = step {
        collect_child(root, motion, (&context, cull), &mut out);
    }
    let layer = out.close();
    match cull {
        Some(_) => motion.end_culled_frame(root.store()),
        None => motion.end_frame(),
    }
    layer
}

pub(crate) fn collect_overlay(
    root: LayerRef<'_>,
    root_scale: f32,
    shown: Option<&mut ShownSink<'_>>,
    scenes: &mut FrameScenes,
) -> LayerIndex {
    collect_root(
        root,
        (root.store().update(), shown),
        (None, None),
        &mut LayerMotion::default(),
        root_scale,
        scenes,
    )
}

// The content of the layer of `visit`, walked under `settings` from the
// origin of a surface of its own, translated or not, its shapes cut by
// `rounding`, into a layer beneath `parent`, and whether it draws text or an
// image. The walk records how it draws each record into the list of its
// parent's walk.
fn surface_content(
    visit: &Visit<'_>,
    motion: &mut LayerMotion,
    (settings, translated, rounding): (&WalkSettings<'_>, bool, Option<ClipRounding>),
    parent: &mut SceneWriter<'_, '_>,
) -> (LayerIndex, bool) {
    let context = WalkContext {
        offset: Point::default(),
        visual_clip: rounding.map(|rounding| rounding.rect),
        rounding,
        snap_anchor: None,
        translated,
        settings,
        cull: None,
    };
    let saved_clip = parent.shown().map(ShownSink::widen_clip_for_surface);
    let mut content = parent.open_child();
    let has_pixel_sensitive_subtree =
        collect_into(visit, motion, &context, LayerClip::OfLayer, &mut content);
    let layer = content.close();
    if let Some(saved) = saved_clip {
        leave_shown_clip(saved, parent);
    }
    (layer, has_pixel_sensitive_subtree)
}

// Pushes into `parent` the child that draws `layer` through a surface of its
// own, its content a layer beneath `parent` and the shadows pushed since
// `shadows_before` anchored as it snaps, and says whether its subtree draws
// text or an image. The walk of its content records how it draws each
// record into `parent`'s list when `shown` places it.
fn isolated_child(
    visit: &Visit<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    (mesh, shown, shadows_before): (Option<MeshChildren>, Option<ShownSpace>, ShadowMark),
    (to_parent, transform): (ProjectiveTransform, ProjectiveTransform),
    parent: &mut SceneWriter<'_, '_>,
) -> bool {
    let (layer, graphics) = (visit.layer, visit.graphics);
    let around = context.settings.paint;
    let local_alpha = content_alpha(graphics) * around.alpha;
    let translated = context.translated || layer.translated_content_context();
    let mut filter = None;
    let (paint, alpha) = surface_paint(visit, around, &mut filter);
    let content_hash = content_key(
        layer,
        ContentMotion::from(translated),
        context.settings.update,
    ) ^ paint_key(paint);
    let cache_policy = surface_cache_policy(layer, mesh.as_ref());
    let nominal_scale = layer_uniform_scale(graphics);
    let held = motion.held_raster(
        layer,
        (nominal_scale, cache_policy),
        (content_hash, context.settings.update),
    );
    let mut raster_scale = context
        .settings
        .raster_scale
        .within(nominal_scale, held.surface);
    if graphics.backdrop_effect.is_some() && uniform_scale_translation(to_parent).is_none() {
        raster_scale = raster_scale.within(nominal_scale, held.surface);
    }
    let (rounding, corner_radii) = isolated_rounding(visit, transform, raster_scale);
    let content_settings = WalkSettings {
        raster_scale,
        light: &context.settings.light.within(&transform, graphics),
        wants_pixel_sensitive: context.settings.wants_pixel_sensitive
            || (!context.translated && context.snap_anchor.is_none()),
        update: context.settings.update,
        in_space: context.settings.in_space || mesh.is_some(),
        shown,
        paint,
        retained: None,
    };
    let content_place = (&content_settings, translated, rounding);
    let (content, has_pixel_sensitive_subtree) =
        surface_content(visit, motion, content_place, parent);
    let parent_bounds = transform.bounds_for_rect(visit.bounds);
    let rigid = context.translated || has_pixel_sensitive_subtree;
    let snap_anchor = context
        .snap_anchor
        .or_else(|| rigid.then(|| rigid_snap_anchor(parent_bounds)));
    let cacheable = cache_policy.keeps_pixels() && !parent.contains_backdrop(content);
    let held = if cacheable {
        held
    } else {
        HeldRaster::exact(nominal_scale)
    };
    let own_scale = held.own_scale(nominal_scale);
    let drawn = (own_scale, corner_radii.is_some());
    let in_place =
        mesh.is_none() && can_draw_in_place(visit, transform, drawn, || parent.view(content));
    let surface_scale = if in_place { own_scale } else { held.surface };
    motion.record(layer, (nominal_scale, held.drawn(in_place)), content_hash);
    let effects = resting_glass_effects(graphics, alpha, local_alpha, || {
        draws_nothing(parent.view(content))
    });
    let (z_index, node_id) = (parent.bank().next_z(), layer.node_id());
    // Built where it is pushed: a child built once and moved to either push
    // stays on the stack, and its push copies it with a memcpy.
    let child = move || ChildLayer {
        z_index,
        node_id,
        local_bounds: visit.bounds,
        transform,
        clip: context.visual_clip,
        corner_radii,
        alpha: effects.alpha,
        blend_mode: graphics.blend_mode,
        snap_anchor,
        surface_scale,
        content_hash: rounded_content_key(content_hash, rounding),
        cache_policy,
        in_place,
        content,
        extras: None,
    };
    let extras = ChildExtras {
        effect: effects.effect,
        backdrop: effects.backdrop,
        backdrop_alpha: local_alpha,
        mesh,
    };
    if extras.backdrop.is_some() {
        push_backdrop_child((child(), extras), shadows_before, parent);
    } else {
        assign_shadow_anchor(parent.bank(), shadows_before, snap_anchor);
        parent.push_child(child(), extras);
    }
    has_pixel_sensitive_subtree
}

#[derive(Clone, Copy)]
enum LayerClip {
    OfLayer,
    Rounded,
    Applied,
}

fn collect_into(
    visit: &Visit<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    clip_mode: LayerClip,
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    if paints_content(visit.graphics) {
        return collect_painted(visit, motion, context, clip_mode, out);
    }
    collect_content(visit, motion, context, clip_mode, out)
}

fn content_context_for<'s>(visit: &Visit<'_>, context: &WalkContext<'s>) -> ContentContext<'s> {
    let layer = visit.layer;
    let layer_bounds = visit.bounds.translate(context.offset.x, context.offset.y);
    let allow_rigid_snap = context.translated || !layer.motion_context_animated();
    let motion_kind = ContentMotion::from(context.translated);
    let layer_anchor = context.snap_anchor.or_else(|| {
        (allow_rigid_snap && content_needs_rigid_snap(layer, motion_kind))
            .then(|| rigid_snap_anchor(layer_bounds))
    });
    ContentContext {
        // The node's own draws and text sit in its local space, whose origin
        // is the node's, even where its layer is bounded at a coordinator
        // away from it.
        layer_bounds: layer
            .node_rect()
            .translate(context.offset.x, context.offset.y),
        local_layer: context.settings.paint,
        visual_clip: context.visual_clip,
        rounding: context.rounding,
        anchor: layer_anchor,
        motion_context_animated: layer.motion_context_animated() || context.translated,
    }
}

#[inline]
fn translated_anchor(visit: &Visit<'_>, context: &WalkContext<'_>) -> Option<SnapAnchor> {
    if context.snap_anchor.is_some() {
        context.snap_anchor
    } else if !context.translated && visit.layer.translated_content_context() {
        let layer_bounds = visit.bounds.translate(context.offset.x, context.offset.y);
        boundary_anchor(visit.layer, ContentMotion::Still, layer_bounds)
    } else {
        None
    }
}

#[cold]
#[inline(never)]
fn collect_with_shown_clip(
    (visit, own_clip): (&Visit<'_>, Option<Rect>),
    motion: &mut LayerMotion,
    (visual_clip, rounding): (Option<Rect>, Option<ClipRounding>),
    context: &WalkContext<'_>,
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let saved = own_clip.and_then(|clip| enter_shown_clip(clip, context, out));
    let clipped = WalkContext {
        visual_clip,
        rounding,
        ..*context
    };
    let pixel_sensitive = collect_content(visit, motion, &clipped, LayerClip::Applied, out);
    if let Some(saved) = saved {
        leave_shown_clip(saved, out);
    }
    pixel_sensitive
}

// Collects what the layer of `visit` draws in place under the paint of
// `context`, which holds the paint of the layer itself.
fn collect_content(
    visit: &Visit<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    clip_mode: LayerClip,
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let (visual_clip, rounding) = match clip_mode {
        LayerClip::Rounded if context.settings.shown.is_some() => {
            return collect_with_shown_clip(
                (visit, context.rounding.map(|rounding| rounding.rect)),
                motion,
                (context.visual_clip, context.rounding),
                context,
                out,
            );
        }
        LayerClip::Applied | LayerClip::Rounded => (context.visual_clip, context.rounding),
        LayerClip::OfLayer => match visit
            .visual_clip()
            .map(|clip| clip.translate(context.offset.x, context.offset.y))
        {
            Some(own_clip) => {
                let visual_clip = resolve_clip(context.visual_clip, Some(own_clip));
                let rounding = rounding_within(Some(own_clip), context);
                if context.settings.shown.is_some() {
                    return collect_with_shown_clip(
                        (visit, Some(own_clip)),
                        motion,
                        (visual_clip, rounding),
                        context,
                        out,
                    );
                }
                (visual_clip, rounding)
            }
            None => (context.visual_clip, context.rounding),
        },
    };
    let layer = visit.layer;
    if visual_clip.is_some_and(|clip| clip.is_empty()) {
        return context.settings.wants_pixel_sensitive && layer_has_pixel_sensitive_subtree(layer);
    }
    let translated = context.translated || layer.translated_content_context();
    let translated_anchor = translated_anchor(visit, context);
    let child_context = WalkContext {
        offset: context.offset,
        visual_clip,
        rounding,
        snap_anchor: translated_anchor,
        translated,
        settings: context.settings,
        cull: context.cull,
    };
    if context.settings.in_space || visit.graphics.space.is_some() {
        let content = content_context_for(visit, &child_context);
        return collect_space_children(layer, motion, (&child_context, &content), out);
    }
    let content_offset = layer.content_offset();
    if context.settings.retained.is_some()
        && try_collect_retained(
            visit,
            content_offset,
            (context, &child_context, translated),
            motion,
            out,
        )
    {
        return false;
    }
    collect_layer_entries(visit, content_offset, &child_context, motion, out)
}

#[inline(never)]
fn push_own_item<'s>(
    visit: &Visit<'_>,
    child_context: &WalkContext<'s>,
    content: &mut Option<ContentContext<'s>>,
    out: &mut SceneWriter<'_, '_>,
    item: ItemRef<'_>,
) {
    let content = content.get_or_insert_with(|| content_context_for(visit, child_context));
    push_content(out.bank(), item, content);
}

fn collect_layer_entries<'s>(
    visit: &Visit<'_>,
    content_offset: Point,
    child_context: &WalkContext<'s>,
    motion: &mut LayerMotion,
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let layer = visit.layer;
    let mut has_pixel_sensitive_subtree =
        child_context.settings.wants_pixel_sensitive && layer.own_draw_facts().pixel_sensitive;
    let mut content: Option<ContentContext<'s>> = None;
    let raw_items = layer.store().items(layer.id());
    let owned = layer.owned_leaves();
    let mut leaf_cull = None;
    let (snap, mut next_leaf) = if let Some(first) = owned.first() {
        (
            LeafSnap::for_layer(layer, ContentMotion::from(child_context.translated)),
            first.item_start(),
        )
    } else {
        (LeafSnap::TranslatedOnly, usize::MAX)
    };
    let total = raw_items.len();
    let mut pos = 0usize;
    let mut leaf_cursor = 0usize;
    while pos < total {
        if pos == next_leaf {
            if owned.len() >= MANY_LEAVES
                && let Some(cull) = child_context.cull
            {
                let cull = leaf_cull.get_or_insert_with(|| {
                    cull.leaf_cull(Point::new(
                        child_context.offset.x + content_offset.x,
                        child_context.offset.y + content_offset.y,
                    ))
                });
                (leaf_cursor, pos) = collect_near_leaves(
                    layer,
                    (owned, leaf_cursor, pos),
                    (content_offset, raw_items),
                    (child_context, snap, cull),
                    out,
                );
            } else {
                while let Some(&leaf) = owned.get(leaf_cursor)
                    && leaf.item_start() == pos
                {
                    leaf_cursor += 1;
                    pos += leaf.item_len();
                    has_pixel_sensitive_subtree |= collect_owned_leaf(
                        layer,
                        leaf,
                        (content_offset, raw_items),
                        (child_context, snap),
                        out,
                    );
                }
            }
            next_leaf = owned
                .get(leaf_cursor)
                .copied()
                .map_or(usize::MAX, OwnedLeaf::item_start);
            continue;
        }
        let mut cull = None;
        // The walk leaves out children alone, so an own item asks nothing.
        if let Some(walk) = child_context.cull
            && raw_items[pos].as_child().is_some()
        {
            let ahead = &raw_items[pos..next_leaf.min(total)];
            let (left_out, step) = walk.pass_over(layer.store(), layer.id(), ahead);
            pos += left_out;
            let Some(step) = step else { continue };
            cull = step;
        }
        let raw = raw_items[pos];
        pos += 1;
        has_pixel_sensitive_subtree |= match layer.resolve_item(raw) {
            ItemRef::Layer(child_layer) => {
                collect_child(child_layer, motion, (child_context, cull), out)
            }
            ItemRef::Leaf(inline) => collect_inline(inline, content_offset, child_context, out),
            item => {
                push_own_item(visit, child_context, &mut content, out, item);
                false
            }
        };
    }
    if leaf_cursor < owned.len() {
        has_pixel_sensitive_subtree |= collect_trailing_leaves(
            layer,
            owned,
            raw_items,
            content_offset,
            (child_context, snap, leaf_cursor),
            out,
        );
    }
    has_pixel_sensitive_subtree
}

fn is_hidden_transparent_graphics(graphics: &GraphicsLayer) -> bool {
    layer_composite_params(graphics)
        .is_some_and(|(alpha, blend)| alpha == 0.0 && blend == BlendMode::SrcOver)
}

fn child_clip_context<'s>(
    visit: &Visit<'_>,
    child_offset: Point,
    child_anchor: Option<SnapAnchor>,
    (context, cull, radius): (&WalkContext<'s>, Option<&'s Cull<'s>>, Option<f32>),
) -> (WalkContext<'s>, LayerClip) {
    match radius {
        Some(radius) => {
            let clip = visit
                .visual_clip()
                .map(|clip| clip.translate(child_offset.x, child_offset.y));
            (
                WalkContext {
                    offset: child_offset,
                    visual_clip: resolve_clip(context.visual_clip, clip),
                    rounding: clip.map(|rect| ClipRounding { rect, radius }),
                    snap_anchor: child_anchor,
                    settings: context.settings,
                    cull,
                    ..*context
                },
                LayerClip::Rounded,
            )
        }
        None => (
            WalkContext {
                offset: child_offset,
                snap_anchor: child_anchor,
                settings: context.settings,
                cull,
                ..*context
            },
            LayerClip::OfLayer,
        ),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChildGraphics {
    Default,
    Custom,
}

#[inline(never)]
fn collect_custom_direct_child(
    visit: &Visit<'_>,
    motion: &mut LayerMotion,
    (context, cull, radius): (&WalkContext<'_>, Option<&Cull<'_>>, Option<f32>),
    (child_offset, child_bounds, child_anchor): (Point, Rect, Option<SnapAnchor>),
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let child = visit.layer;
    let shadows_from = out.bank().shadow_mark();
    if layer_casts_shadow(visit.graphics) {
        push_direct_layer_shadow(
            child,
            (child_offset, child_bounds),
            child_anchor,
            context,
            out.bank(),
        );
    }
    record_drawn(child, context, Drawn::InPlace(shadows_from), out);
    let (child_context, clip_mode) =
        child_clip_context(visit, child_offset, child_anchor, (context, cull, radius));
    if visit.graphics.backdrop_effect.is_some() {
        push_backdrop_layer(child, child_offset, &child_context, out);
    }
    if paints_content(visit.graphics) {
        return collect_painted(visit, motion, &child_context, clip_mode, out);
    }
    collect_content(visit, motion, &child_context, clip_mode, out)
}

fn collect_direct_child(
    visit: &Visit<'_>,
    kind: ChildGraphics,
    motion: &mut LayerMotion,
    (context, cull, translation, radius): (&WalkContext<'_>, Option<&Cull<'_>>, Point, Option<f32>),
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let (child, custom) = (visit.layer, kind == ChildGraphics::Custom);
    if custom && is_empty_opaque_resting_glass_graphics(child, visit.graphics) {
        return collect_isolated_child(visit, motion, context, None, out);
    }
    let child_offset = Point::new(
        context.offset.x + translation.x,
        context.offset.y + translation.y,
    );
    let child_bounds = visit.bounds.translate(child_offset.x, child_offset.y);
    if clipped_away(visit, child_bounds, context.visual_clip) {
        return hidden_child_result(child, context, out);
    }
    let child_anchor = context
        .snap_anchor
        .or_else(|| context.translated.then(|| rigid_snap_anchor(child_bounds)));
    if !custom {
        record_drawn(child, context, Drawn::DirectAt(child_offset), out);
        let child_context = WalkContext {
            offset: child_offset,
            snap_anchor: child_anchor,
            cull,
            ..*context
        };
        return collect_content(visit, motion, &child_context, LayerClip::OfLayer, out);
    }
    collect_custom_direct_child(
        visit,
        motion,
        (context, cull, radius),
        (child_offset, child_bounds, child_anchor),
        out,
    )
}

fn collect_child(
    child: LayerRef<'_>,
    motion: &mut LayerMotion,
    (context, cull): (&WalkContext<'_>, Option<&Cull<'_>>),
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let (kind, graphics) = if child.has_graphics_layer() {
        (ChildGraphics::Custom, child.graphics_layer())
    } else {
        (ChildGraphics::Default, &GraphicsLayer::DEFAULT)
    };
    let visit = Visit {
        layer: child,
        graphics,
        bounds: child.local_bounds(),
    };
    if kind == ChildGraphics::Custom && is_hidden_transparent_graphics(graphics) {
        return hidden_child_result(child, context, out);
    }
    // A rounded clip draws in place inside another one too: the outer one
    // drew in place only with every rounded layer under it clear of its
    // corners, where it cuts as its rect does, so the inner radius replaces it.
    let (translation, radius) = match child_placement(&visit, context.settings.raster_scale) {
        Placement::Direct(translation) => (translation, None),
        Placement::DirectRounded(translation, radius) => (translation, Some(radius)),
        Placement::Isolated => {
            return collect_isolated_child(&visit, motion, context, None, out);
        }
    };
    collect_direct_child(
        &visit,
        kind,
        motion,
        (context, cull, translation, radius),
        out,
    )
}

#[inline(never)]
fn push_direct_layer_shadow(
    child: LayerRef<'_>,
    (child_offset, child_bounds): (Point, Rect),
    child_anchor: Option<SnapAnchor>,
    context: &WalkContext<'_>,
    scene: &mut SceneBank,
) {
    let shadow_clip = resolve_clip(
        context.visual_clip,
        child
            .shadow_clip()
            .map(|clip| clip.translate(child_offset.x, child_offset.y)),
    );
    let shadows_before = scene.shadow_mark();
    push_layer_shadow(
        scene,
        child.graphics_layer(),
        child_bounds,
        child_bounds,
        shadow_clip,
        (context.settings.light.seen(), context.settings.paint),
    );
    assign_shadow_anchor(scene, shadows_before, child_anchor);
}

#[inline(never)]
fn collect_isolated_child(
    visit: &Visit<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    mesh: Option<MeshChildren>,
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    let child = visit.layer;
    let to_parent = child.transform_to_parent();
    let transform = to_parent.then(ProjectiveTransform::translation(
        context.offset.x,
        context.offset.y,
    ));
    let child_bounds = transform.bounds_for_rect(visit.bounds);
    if mesh.is_none() && isolated_clipped_away(visit, transform, context.visual_clip) {
        record_hidden(child, context, out);
        return context.settings.wants_pixel_sensitive
            && direct_translation(to_parent).is_some()
            && layer_has_pixel_sensitive_subtree(child);
    }
    let shadows_before = out.bank().shadow_mark();
    if layer_casts_shadow(visit.graphics) {
        let shadow_clip = resolve_clip(
            context.visual_clip,
            child.clip_to_bounds().then_some(child_bounds),
        );
        push_isolated_layer_shadow(
            out.bank(),
            visit.graphics,
            (visit.bounds, child_bounds),
            transform,
            shadow_clip,
            (context.settings.light.seen(), context.settings.paint),
        );
    }
    let shown = surface_space(visit, transform, context);
    let has_pixel_sensitive_subtree = isolated_child(
        visit,
        motion,
        context,
        (mesh, shown, shadows_before),
        (to_parent, transform),
        out,
    );
    out.bank().advance_z();
    // A surface whose content's walk recorded how it drew each record draws
    // as in place does: a change beneath it changes what it changes there.
    let drawn = match shown {
        Some(_) => Drawn::Isolated(shadows_before),
        None => Drawn::Composite(shadows_before),
    };
    record_drawn(child, context, drawn, out);
    direct_translation(to_parent).is_some() && has_pixel_sensitive_subtree
}

#[cfg(test)]
#[path = "tests/collect_tests.rs"]
mod tests;
