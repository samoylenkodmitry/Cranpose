use std::sync::Arc;

use cranpose_core::{NodeId, SceneUpdate};
use cranpose_render_common::{
    graph::{CachePolicy, ProjectiveTransform},
    layer_composition::{layer_composite_params, local_content_layer_for},
    layer_shadow::ShadowLight,
    layer_transform::layer_uniform_scale,
    primitive_emit::resolve_clip,
    scene_store::{self, ItemRef, LayerRef},
    space::SeenDoor,
};
use cranpose_ui_graphics::{
    BlendMode, CompositingStrategy, GraphicsLayer, Point, Rect, RenderEffect,
    opaque_resting_liquid_glass,
    space::{Camera, Light, MeshSurface, Multisample},
};
use smallvec::SmallVec;

use crate::{
    frame::draws_nothing,
    pipeline::{layer_casts_shadow, push_layer_shadow},
    scene::{
        BackdropLayer, ClipRounding, ContentContext, LayerRoundedClip, RunDraw, SnapAnchor,
        clip_holds,
    },
    scenes::{FrameScenes, LayerIndex, SceneBank, SceneView, SceneWriter},
    target_state::Cull,
};

mod backdrop_space;
mod layer_motion;
mod owned_leaf;
mod push_content;
mod raster_scale;
mod retained;
mod rigid_snap;
mod rounded_clip_corners;
mod shown;
mod space_children;
use backdrop_space::{detach_flat_backdrop, resting_glass_effects, wrap_backdrop_in_own_space};
pub(crate) use layer_motion::LayerMotion;
use owned_leaf::collect_owned_leaf;
use push_content::{assign_shadow_anchor, push_content};
pub(crate) use push_content::{assign_snap_anchor_since, snap_mark};
use raster_scale::RasterScale;
use retained::try_collect_retained;
pub(crate) use retained::{RetainedCollect, RetainedSkip};
use rigid_snap::{
    ContentMotion, boundary_anchor, content_needs_rigid_snap, layer_has_pixel_sensitive_subtree,
    rigid_snap_anchor,
};
use rounded_clip_corners::{
    content_admits_rounded_clip, content_takes_rounded_clip, rounded_clip_for_layer,
};
use shown::{
    Drawn, ShownSpace, clipped_away, culled, isolated_clipped_away, outside_clip, record_drawn,
    record_hidden, surface_space,
};
pub(crate) use shown::{ShownArea, ShownRecord};
use space_children::collect_space_children;

const AFFINE_TOLERANCE: f32 = 1e-4;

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
    pub(crate) rounded_clip: Option<LayerRoundedClip>,
    pub(crate) alpha: f32,
    pub(crate) blend_mode: BlendMode,
    pub(crate) effect: Option<RenderEffect>,
    pub(crate) backdrop: Option<RenderEffect>,
    pub(crate) backdrop_alpha: f32,
    pub(crate) snap_anchor: Option<SnapAnchor>,
    pub(crate) surface_scale: f32,
    pub(crate) content_hash: u64,
    pub(crate) cache_policy: CachePolicy,
    pub(crate) in_place: bool,
    // The layer of the frame's scenes that holds the child's content.
    pub(crate) content: LayerIndex,
    // For a mesh surface in a scene: its meshes, its owner first, in the
    // scene's 3D pass in place of a composite; empty for a flat layer.
    pub(crate) mesh: MeshChildren,
}

pub(crate) type MeshChildren = SmallVec<[Arc<MeshChild>; 1]>;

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
    light: ShadowLight,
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
    retained: Option<RetainedCollect<'s>>,
}

pub(crate) fn direct_translation(transform: ProjectiveTransform) -> Option<Point> {
    uniform_scale_translation(transform)
        .filter(|(scale, _)| (scale - 1.0).abs() <= AFFINE_TOLERANCE)
        .map(|(_, translation)| translation)
}

pub(crate) fn uniform_scale_translation(transform: ProjectiveTransform) -> Option<(f32, Point)> {
    let matrix = transform.matrix();
    let scale = matrix[0][0];
    if scale <= 0.0
        || (matrix[1][1] - scale).abs() > AFFINE_TOLERANCE
        || matrix[0][1].abs() > AFFINE_TOLERANCE
        || matrix[1][0].abs() > AFFINE_TOLERANCE
        || matrix[2][0].abs() > AFFINE_TOLERANCE
        || matrix[2][1].abs() > AFFINE_TOLERANCE
        || (matrix[2][2] - 1.0).abs() > AFFINE_TOLERANCE
    {
        return None;
    }
    Some((scale, Point::new(matrix[0][2], matrix[1][2])))
}

/// The scale of a `transform` that only scales evenly, turns and moves:
/// affine, with a linear part that is an orthonormal one times the scale.
/// Content drawn at that scale under the rest of the transform resamples
/// nothing.
pub(crate) fn similarity_scale(transform: ProjectiveTransform) -> Option<f32> {
    let [[a, b, _], [c, d, _], perspective] = transform.matrix();
    let near = |value: f32, target: f32| (value - target).abs() <= AFFINE_TOLERANCE;
    let squared = a * a + c * c;
    (near(perspective[0], 0.0)
        && near(perspective[1], 0.0)
        && near(perspective[2], 1.0)
        && squared.is_normal()
        && near((b * b + d * d) / squared, 1.0)
        && near((a * b + c * d) / squared, 0.0))
    .then(|| squared.sqrt())
}

/// The scale a layer whose transform scales by `scale` draws its content at
/// in place, against its parent's, for a layer rasterized at `raster_scale`:
/// one that keeps content's size draws it at the parent's scale, and one
/// that scales at the scale its surface would raster. `None` while its scale
/// moves within a raster it holds, which it keeps compositing.
pub(crate) fn in_place_content_scale(scale: f32, raster_scale: f32) -> Option<f32> {
    if (scale - 1.0).abs() <= AFFINE_TOLERANCE {
        Some(1.0)
    } else {
        ((scale - raster_scale).abs() <= AFFINE_TOLERANCE).then_some(raster_scale)
    }
}

/// Whether an isolated layer can draw its content straight into its parent's
/// pass: its transform only scales evenly at its raster scale, turns and
/// moves it, nothing else about it needs a surface, and its content draws
/// the same under a transform.
fn can_draw_in_place<'a>(
    layer: LayerRef<'_>,
    transform: ProjectiveTransform,
    raster_scale: f32,
    content: impl FnOnce() -> SceneView<'a>,
) -> bool {
    similarity_scale(transform)
        .and_then(|scale| in_place_content_scale(scale, raster_scale))
        .is_some()
        && !layer.needs_surface()
        && layer.backdrop().is_none()
        && rounded_clip_for_layer(layer).is_none()
        && content_draws_in_place(content())
}

/// Whether every part of a layer's content draws the same straight into a
/// transformed pass as into a surface of its own: no backdrop, effect range
/// or shadow that resolves into a texture, nothing that blends other than
/// source-over (it would reach the pixels beneath the layer), no image (its
/// quad's edges are not anti-aliased, where a turned surface filters them),
/// shadow texts and elevation shadows their clips leave whole (a clip turned
/// off the pixel grid is no scissor; a text's own glyphs are cut to its clip
/// before the turn), no rounding a clip cuts into (only a scissor cuts it),
/// and children that draw in place unclipped.
fn content_draws_in_place(content: SceneView<'_>) -> bool {
    let whole =
        |rect: Rect, clip: Option<Rect>| clip.is_none_or(|clip| clip.intersect(rect) == Some(rect));
    let run_draws_alike = |run: &RunDraw| {
        !run.placement.rounding_cut()
            && run
                .segment_records()
                .all(|segment| segment.blend == BlendMode::SrcOver)
    };
    content.backdrop_layers().is_empty()
        && content.effect_layers().is_empty()
        && content.runs().iter().all(run_draws_alike)
        && content.shadow_draws().iter().all(|shadow| {
            !shadow.requires_surface()
                && shadow
                    .texts
                    .iter()
                    .all(|text| whole(text.rect, text.clip()))
        })
        && content
            .rrect_shadows()
            .iter()
            .all(|shadow| whole(shadow.shadow.bounds, shadow.clip))
        && content.images().is_empty()
        && content
            .children()
            .iter()
            .all(|child| child.in_place && child.clip.is_none())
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

fn child_placement(layer: LayerRef<'_>, raster_scale: RasterScale) -> Placement {
    let translation = match layer.placement() {
        scene_store::Placement::At(origin) => Some(origin),
        scene_store::Placement::By(transform) => direct_translation(transform),
    };
    let Some(translation) = translation else {
        return Placement::Isolated;
    };
    if layer.needs_surface() {
        return Placement::Isolated;
    }
    match rounded_clip_for_layer(layer) {
        Some(clip) if !content_admits_rounded_clip(layer, clip, raster_scale) => {
            content_takes_rounded_clip(layer, clip, raster_scale)
                .map_or(Placement::Isolated, |radius| {
                    Placement::DirectRounded(translation, radius)
                })
        }
        _ => Placement::Direct(translation),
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
    (update, mut shown): (SceneUpdate, Option<&mut Vec<ShownRecord>>),
    (cull, retained): (Option<&Cull<'_>>, Option<RetainedCollect<'_>>),
    motion: &mut LayerMotion,
    root_scale: f32,
    scenes: &mut FrameScenes,
) -> LayerIndex {
    let shown_space = shown.is_some().then_some(ShownSpace::ROOT);
    if let Some(shown) = shown.as_deref_mut() {
        scenes.lend_shown(shown);
    }
    let settings = WalkSettings {
        raster_scale: RasterScale::Exact(root_scale),
        light: ShadowLight::for_window(
            root.local_bounds().width,
            root.local_bounds().height,
            1.0,
            root_scale,
        ),
        wants_pixel_sensitive: false,
        update,
        in_space: false,
        shown: shown_space,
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
    let mut out = scenes.open_root();
    collect_child(root, motion, &context, &mut out);
    let layer = out.close();
    if let Some(shown) = shown {
        scenes.return_shown(shown);
    }
    match cull {
        Some(_) => motion.end_culled_frame(root.store()),
        None => motion.end_frame(),
    }
    layer
}

pub(crate) fn collect_overlay(
    root: LayerRef<'_>,
    (root_scale, shown): (f32, Option<&mut Vec<ShownRecord>>),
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

#[inline(never)]
fn push_backdrop_layer(
    layer: LayerRef<'_>,
    offset: Point,
    context: &WalkContext<'_>,
    scene: &mut SceneWriter<'_>,
) {
    let Some(effect) = layer.backdrop() else {
        return;
    };
    let local_layer = local_content_layer_for(layer.graphics_layer());
    let rect = layer.local_bounds().translate(offset.x, offset.y);
    let clip = resolve_clip(
        context.visual_clip,
        layer
            .visual_clip_rect()
            .map(|clip| clip.translate(offset.x, offset.y)),
    );
    let rounded_clip = rounded_clip_for_layer(layer).map(|clip| LayerRoundedClip {
        rect: clip.rect.translate(offset.x, offset.y),
        radii: clip.radii,
    });
    let snap_anchor = context
        .snap_anchor
        .or_else(|| rigid_snap_anchor(rect, &local_layer));
    scene.push_backdrop_layer(BackdropLayer {
        node_id: layer.node_id(),
        alpha: local_layer.alpha,
        rect,
        clip,
        reach: context.visual_clip,
        rounded_clip,
        snap_anchor,
        effect: effect.clone(),
        z_index: 0,
    });
}

/// The walk's light seen from `layer`'s own space, which an isolated
/// layer's content is collected in.
fn light_in_layer(layer: LayerRef<'_>, context: &WalkContext<'_>) -> ShadowLight {
    let to_parent = layer
        .transform_to_parent()
        .then(ProjectiveTransform::translation(
            context.offset.x,
            context.offset.y,
        ));
    let scale = uniform_scale_translation(to_parent).map_or_else(
        || layer_uniform_scale(layer.graphics_layer()),
        |(scale, _)| scale,
    );
    let origin = to_parent.map_point(Point::default());
    context.settings.light.in_space(origin.x, origin.y, scale)
}

/// The key of what `layer` draws. A layer whose content changed in update
/// `update` and in the one before gets a key of this update alone instead
/// of a hash of its content: the content is new, so the cache treats it as
/// it treats content that changes, without the hashing.
fn content_key(layer: LayerRef<'_>, translated: bool, update: SceneUpdate) -> u64 {
    const CHURN_SALT: u64 = 0x6a09_e667_f3bc_c909;
    if layer.content_churns(update) {
        let number = u64::from(update.since(SceneUpdate::default()));
        return number.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ CHURN_SALT;
    }
    if translated {
        layer.translated_target_content_hash()
    } else {
        layer.target_content_hash()
    }
}

// The content of the layer of `visit`, walked under `settings` from the
// origin of a surface of its own, translated or not, into a layer beneath
// `parent`, and whether it draws text or an image. The walk records how it
// draws each record into the list of its parent's walk.
fn surface_content(
    visit: &Visit<'_>,
    motion: &mut LayerMotion,
    (settings, translated): (&WalkSettings<'_>, bool),
    parent: &mut SceneWriter<'_>,
) -> (LayerIndex, bool) {
    let context = WalkContext {
        offset: Point::default(),
        visual_clip: None,
        rounding: None,
        snap_anchor: None,
        translated,
        settings,
        cull: None,
    };
    let mut content = parent.open_child();
    let has_pixel_sensitive_subtree = collect_into(visit, motion, &context, &mut content);
    (content.close(), has_pixel_sensitive_subtree)
}

// The child that draws `layer` through a surface of its own, its content a
// layer beneath `parent`, and whether its subtree draws text or an image.
// The walk of its content records how it draws each record into `parent`'s
// list when `shown` places it.
fn isolated_child(
    layer: LayerRef<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    (mesh, shown): (MeshChildren, Option<ShownSpace>),
    parent: &mut SceneWriter<'_>,
) -> (ChildLayer, bool) {
    let visit = Visit::of(layer);
    let graphics = visit.graphics;
    let local_layer = local_content_layer_for(graphics);
    let translated = context.translated || layer.translated_content_context();
    let content_hash = content_key(layer, translated, context.settings.update);
    // Mesh surfaces always render offscreen before the 3D pass reads them, so
    // keeping their 2D texture avoids re-rendering static UI when the mesh or
    // camera animates.
    let cache_policy = if !mesh.is_empty() && !layer.cache_policy().keeps_pixels() {
        CachePolicy::Auto
    } else {
        layer.cache_policy()
    };
    let nominal_scale = layer_uniform_scale(graphics);
    let retained_scale = if cache_policy.keeps_pixels() {
        motion.retained_scale(layer.node_id(), nominal_scale, content_hash)
    } else {
        nominal_scale
    };
    let mut raster_scale = context
        .settings
        .raster_scale
        .within(nominal_scale, retained_scale);
    if graphics.backdrop_effect.is_some()
        && uniform_scale_translation(layer.transform_to_parent()).is_none()
    {
        raster_scale = raster_scale.within(nominal_scale, retained_scale);
    }
    let content_settings = WalkSettings {
        raster_scale,
        light: light_in_layer(layer, context),
        wants_pixel_sensitive: context.settings.wants_pixel_sensitive
            || (!context.translated && context.snap_anchor.is_none()),
        update: context.settings.update,
        in_space: context.settings.in_space || !mesh.is_empty(),
        shown,
        retained: None,
    };
    let (content, has_pixel_sensitive_subtree) =
        surface_content(&visit, motion, (&content_settings, translated), parent);
    let transform = layer
        .transform_to_parent()
        .then(ProjectiveTransform::translation(
            context.offset.x,
            context.offset.y,
        ));
    let parent_bounds = transform.bounds_for_rect(visit.bounds);
    let rigid = context.translated || has_pixel_sensitive_subtree;
    let snap_anchor = context.snap_anchor.or_else(|| {
        rigid
            .then(|| rigid_snap_anchor(parent_bounds, &local_layer))
            .flatten()
    });
    let alpha = if graphics.compositing_strategy == CompositingStrategy::ModulateAlpha {
        1.0
    } else {
        GraphicsLayer::composite_alpha_8bit(graphics.alpha)
    };
    let cacheable = cache_policy.keeps_pixels() && !parent.contains_backdrop(content);
    let surface_scale = if cacheable {
        retained_scale
    } else {
        nominal_scale
    };
    motion.record_scale(layer, surface_scale, content_hash);
    let in_place = mesh.is_empty()
        && can_draw_in_place(layer, transform, surface_scale, || parent.view(content));
    let effects = resting_glass_effects(graphics, alpha, local_layer.alpha, || {
        draws_nothing(parent.view(content))
    });
    let child = ChildLayer {
        z_index: parent.bank().next_z(),
        node_id: layer.node_id(),
        local_bounds: visit.bounds,
        transform,
        clip: context.visual_clip,
        rounded_clip: rounded_clip_for_layer(layer),
        alpha: effects.alpha,
        blend_mode: graphics.blend_mode,
        effect: effects.effect,
        backdrop: effects.backdrop,
        backdrop_alpha: local_layer.alpha,
        snap_anchor,
        surface_scale,
        content_hash,
        cache_policy,
        in_place,
        content,
        mesh,
    };
    (child, has_pixel_sensitive_subtree)
}

fn collect_into(
    visit: &Visit<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    out: &mut SceneWriter<'_>,
) -> bool {
    let layer = visit.layer;
    let local_layer = local_content_layer_for(visit.graphics);
    let layer_bounds = visit.bounds.translate(context.offset.x, context.offset.y);
    let layer_clip = visit
        .visual_clip()
        .map(|clip| clip.translate(context.offset.x, context.offset.y));
    let visual_clip = resolve_clip(context.visual_clip, layer_clip);
    if visual_clip.is_some_and(|clip| clip.is_empty()) {
        return context.settings.wants_pixel_sensitive && layer_has_pixel_sensitive_subtree(layer);
    }
    let rounding = rounding_within(layer_clip, context);
    let translated = context.translated || layer.translated_content_context();
    let allow_rigid_snap = translated || !layer.motion_context_animated();
    let boundary_anchor = boundary_anchor(
        layer,
        ContentMotion::from(context.translated),
        layer_bounds,
        &local_layer,
    );
    let translated_anchor = context.snap_anchor.or(boundary_anchor);
    let motion_kind = ContentMotion::from(translated);
    let layer_anchor = translated_anchor.or_else(|| {
        (allow_rigid_snap && content_needs_rigid_snap(layer, motion_kind))
            .then(|| rigid_snap_anchor(layer_bounds, &local_layer))
            .flatten()
    });
    let content = ContentContext {
        // The node's own draws and text sit in its local space, whose origin
        // is the node's, even where its layer is bounded at a coordinator
        // away from it.
        layer_bounds: layer
            .node_rect()
            .translate(context.offset.x, context.offset.y),
        local_layer: &local_layer,
        visual_clip,
        rounding,
        anchor: layer_anchor,
        motion_context_animated: layer.motion_context_animated() || translated,
    };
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
        return collect_space_children(layer, motion, (&child_context, &content), out);
    }
    let content_offset = layer.content_offset();
    if context.settings.retained.is_some()
        && try_collect_retained(
            layer,
            content_offset,
            (context, &child_context, &content, translated),
            motion,
            out,
        )
    {
        return false;
    }
    collect_layer_entries(
        layer,
        content_offset,
        (&child_context, &content, allow_rigid_snap),
        motion,
        out,
    )
}

fn collect_layer_entries(
    layer: LayerRef<'_>,
    content_offset: Point,
    (child_context, content, allow_rigid_snap): (&WalkContext<'_>, &ContentContext<'_>, bool),
    motion: &mut LayerMotion,
    out: &mut SceneWriter<'_>,
) -> bool {
    let mut has_pixel_sensitive_subtree =
        child_context.settings.wants_pixel_sensitive && layer.own_draw_facts().pixel_sensitive;
    let owned = layer.owned_leaves();
    if owned.is_empty() {
        for child in layer.items() {
            has_pixel_sensitive_subtree |= match child {
                ItemRef::Layer(child_layer) => {
                    collect_child(child_layer, motion, child_context, out)
                }
                ItemRef::Leaf(inline) => collect_inline(inline, content_offset, child_context, out),
                _ => {
                    push_content(out.bank(), child, content);
                    false
                }
            };
        }
        return has_pixel_sensitive_subtree;
    }
    let total = layer.item_count();
    let mut pos = 0usize;
    let mut leaf_cursor = 0usize;
    while pos < total {
        while let Some(&leaf) = owned.get(leaf_cursor)
            && leaf.item_start() == pos
        {
            leaf_cursor += 1;
            pos += leaf.item_len();
            has_pixel_sensitive_subtree |=
                collect_owned_leaf(layer, leaf, (child_context, content, allow_rigid_snap), out);
        }
        let Some(child) = layer.item(pos) else {
            break;
        };
        pos += 1;
        has_pixel_sensitive_subtree |= match child {
            ItemRef::Layer(child_layer) => collect_child(child_layer, motion, child_context, out),
            ItemRef::Leaf(inline) => collect_inline(inline, content_offset, child_context, out),
            _ => {
                push_content(out.bank(), child, content);
                false
            }
        };
    }
    while let Some(&leaf) = owned.get(leaf_cursor) {
        leaf_cursor += 1;
        has_pixel_sensitive_subtree |=
            collect_owned_leaf(layer, leaf, (child_context, content, allow_rigid_snap), out);
    }
    has_pixel_sensitive_subtree
}

fn is_empty_opaque_resting_glass(child: LayerRef<'_>, graphics: &GraphicsLayer) -> bool {
    child.items().next().is_none()
        && graphics
            .backdrop_effect
            .as_ref()
            .is_some_and(|effect| opaque_resting_liquid_glass(effect).is_some())
}

fn collect_child(
    child: LayerRef<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    out: &mut SceneWriter<'_>,
) -> bool {
    let Some(cull) = culled(child, context.cull) else {
        return false;
    };
    let visit = Visit::of(child);
    let composite = layer_composite_params(visit.graphics);
    if composite.is_some_and(|(alpha, blend)| alpha == 0.0 && blend == BlendMode::SrcOver) {
        record_hidden(child, context, out);
        return context.settings.wants_pixel_sensitive && layer_has_pixel_sensitive_subtree(child);
    }
    // A rounded clip draws in place inside another one too: the outer one
    // drew in place only with every rounded layer under it clear of its
    // corners, where it cuts as its rect does, so the inner radius replaces it.
    let (translation, radius) = match child_placement(child, context.settings.raster_scale) {
        Placement::Direct(translation) => (translation, None),
        Placement::DirectRounded(translation, radius) => (translation, Some(radius)),
        Placement::Isolated => {
            return collect_isolated_child(child, motion, context, MeshChildren::new(), out);
        }
    };
    if is_empty_opaque_resting_glass(child, visit.graphics) {
        return collect_isolated_child(child, motion, context, MeshChildren::new(), out);
    }
    let child_offset = Point::new(
        context.offset.x + translation.x,
        context.offset.y + translation.y,
    );
    let child_bounds = visit.bounds.translate(child_offset.x, child_offset.y);
    if clipped_away(&visit, child_bounds, context.visual_clip) {
        record_hidden(child, context, out);
        return context.settings.wants_pixel_sensitive && layer_has_pixel_sensitive_subtree(child);
    }
    let child_anchor = context.snap_anchor.or_else(|| {
        context
            .translated
            .then(|| rigid_snap_anchor(child_bounds, &local_content_layer_for(visit.graphics)))
            .flatten()
    });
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
    let (visual_clip, rounding) = match radius {
        Some(radius) => {
            let clip = visit
                .visual_clip()
                .map(|clip| clip.translate(child_offset.x, child_offset.y));
            (
                resolve_clip(context.visual_clip, clip),
                clip.map(|rect| ClipRounding { rect, radius }),
            )
        }
        None => (context.visual_clip, context.rounding),
    };
    let child_context = WalkContext {
        offset: child_offset,
        visual_clip,
        rounding,
        snap_anchor: child_anchor,
        settings: context.settings,
        cull,
        ..*context
    };
    if visit.graphics.backdrop_effect.is_some() {
        push_backdrop_layer(child, child_offset, &child_context, out);
    }
    collect_into(&visit, motion, &child_context, out)
}

// Collects `inline`, a node drawn in its parent's layer, under `context`,
// the walk of its parent's children, whose content `parent_content_offset`
// offsets: its content takes the place, clip and snap anchor a child layer
// that only moves would give it. Returns whether it draws pixel-sensitive
// content, when the walk wants to know.
fn collect_inline(
    inline: LayerRef<'_>,
    parent_content_offset: Point,
    context: &WalkContext<'_>,
    out: &mut SceneWriter<'_>,
) -> bool {
    // A leaf holds no records, so the cull beneath it goes unused.
    if culled(inline, context.cull).is_none() {
        return false;
    }
    // A translation alone places a leaf, past its parent's content offset.
    let placement = inline.origin_in_parent();
    let origin = Point::new(
        placement.x + parent_content_offset.x,
        placement.y + parent_content_offset.y,
    );
    let offset = Point::new(context.offset.x + origin.x, context.offset.y + origin.y);
    let bounds = inline.node_rect().translate(offset.x, offset.y);
    if context
        .visual_clip
        .is_some_and(|clip| outside_clip(bounds, clip) && inline.draws_within_bounds())
    {
        record_hidden(inline, context, out);
        return context.settings.wants_pixel_sensitive && inline.own_draw_facts().pixel_sensitive;
    }
    record_drawn(inline, context, Drawn::Leaf, out);
    let translated = context.translated;
    let rigid = || rigid_snap_anchor(bounds, &GraphicsLayer::DEFAULT);
    let inherited = context
        .snap_anchor
        .or_else(|| translated.then(rigid).flatten());
    let anchor = inherited.or_else(|| {
        ((translated || !inline.motion_context_animated())
            && content_needs_rigid_snap(inline, ContentMotion::from(translated)))
        .then(rigid)
        .flatten()
    });
    let content = ContentContext {
        layer_bounds: bounds,
        local_layer: &GraphicsLayer::DEFAULT,
        visual_clip: context.visual_clip,
        rounding: context.rounding,
        anchor,
        motion_context_animated: inline.motion_context_animated() || translated,
    };
    let bank = out.bank();
    for node in inline.items() {
        push_content(bank, node, &content);
    }
    context.settings.wants_pixel_sensitive && inline.own_draw_facts().pixel_sensitive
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
        context.settings.light,
    );
    assign_shadow_anchor(scene, shadows_before, child_anchor);
}

#[inline(never)]
fn collect_isolated_child(
    child: LayerRef<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    mesh: MeshChildren,
    out: &mut SceneWriter<'_>,
) -> bool {
    let transform = child
        .transform_to_parent()
        .then(ProjectiveTransform::translation(
            context.offset.x,
            context.offset.y,
        ));
    let child_bounds = transform.bounds_for_rect(child.local_bounds());
    if mesh.is_empty() && isolated_clipped_away(child, transform, context.visual_clip) {
        record_hidden(child, context, out);
        return context.settings.wants_pixel_sensitive
            && direct_translation(child.transform_to_parent()).is_some()
            && layer_has_pixel_sensitive_subtree(child);
    }
    let shadow_clip = resolve_clip(
        context.visual_clip,
        child
            .shadow_clip()
            .map(|clip| transform.bounds_for_rect(clip)),
    );
    let shadows_before = out.bank().shadow_mark();
    push_layer_shadow(
        out.bank(),
        child.graphics_layer(),
        child.local_bounds(),
        child_bounds,
        shadow_clip,
        context.settings.light,
    );
    let shown = surface_space(child, transform, context);
    let (mut isolated, has_pixel_sensitive_subtree) =
        isolated_child(child, motion, context, (mesh, shown), out);
    wrap_backdrop_in_own_space(&mut isolated, out);
    assign_shadow_anchor(out.bank(), shadows_before, isolated.snap_anchor);
    detach_flat_backdrop(&mut isolated, out);
    out.push_child(isolated);
    out.bank().advance_z();
    // A surface whose content's walk recorded how it drew each record draws
    // as in place does: a change beneath it changes what it changes there.
    let drawn = match shown {
        Some(_) => Drawn::InPlace(shadows_before),
        None => Drawn::Composite(shadows_before),
    };
    record_drawn(child, context, drawn, out);
    direct_translation(child.transform_to_parent()).is_some() && has_pixel_sensitive_subtree
}

#[cfg(test)]
#[path = "tests/collect_tests.rs"]
mod tests;
