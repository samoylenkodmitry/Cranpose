// The children of a layer that shows a scene or lies in a scene's space,
// and the surfaces the scene's eye sees.

use std::sync::Arc;

use cranpose_render_common::{
    scene_store::{ItemRef, LayerEntry, LayerRef},
    space::{EyeView, SeenSurface, SpaceTree, scene_of},
};
use smallvec::SmallVec;

use super::{
    LayerMotion, MeshChild, SceneDraw, SeenDraw, Visit, WalkContext, WalkSettings, collect_child,
    collect_inline, collect_isolated_child, layer_has_pixel_sensitive_subtree,
    owned_leaf::{LeafSnap, collect_owned_leaf},
    push_content::push_content,
    rigid_snap::ContentMotion,
};
use crate::{scene::ContentContext, scenes::SceneWriter};

// The scene `layer` shows to the window, as the eye of the scene sees it,
// with `context` the walk of its children; `None` when it shows none or its
// bounds lie wholly outside the active clip.
fn window_scene<'a>(
    layer: LayerRef<'a>,
    context: &WalkContext<'_>,
) -> Option<(Arc<SceneDraw>, EyeView<'a>)> {
    // The scene fills its layer's bounds and clips every surface to them.
    let bounds = layer.local_bounds();
    let rect = bounds.translate(context.offset.x, context.offset.y);
    if context
        .visual_clip
        .is_some_and(|clip| rect.intersect(clip).is_none())
    {
        return None;
    }
    let tree = SpaceTree::of(layer)?;
    let view = EyeView::of(&tree, bounds.size());
    let scene = SceneDraw {
        camera: view.camera,
        light: view.seen[0].light,
        rect,
        clip: context.visual_clip,
        seen: view
            .seen
            .iter()
            .map(|seen| SeenDraw {
                through: seen.through,
                light: seen.light,
                door: seen.door,
            })
            .collect(),
        // The window's scene, the tree's first, sets how its pass samples.
        multisample: tree.cells[0].scene.multisample,
    };
    Some((Arc::new(scene), view))
}

// Collects the children of a layer that shows a scene or lies in a
// scene's space, under `context`. The layers in 3D there are the scene's:
// its surfaces draw together where its first child in 3D comes, flat
// children before it under them and the rest over them. Kept out of line:
// a flat layer's walk stops at the check before it.
#[cold]
#[inline(never)]
pub(super) fn collect_space_children(
    layer: LayerRef<'_>,
    motion: &mut LayerMotion,
    (context, content): (&WalkContext<'_>, &ContentContext<'_>),
    out: &mut SceneWriter<'_, '_>,
) -> bool {
    // Only a scene outside every other scene's space shows to the window;
    // one inside is a doorway its window scene draws.
    let is_window_scene = !context.settings.in_space && scene_of(layer).is_some();
    let mut pending = is_window_scene
        .then(|| window_scene(layer, context))
        .flatten();
    let in_space = context.settings.in_space || is_window_scene;
    let settings = WalkSettings {
        in_space,
        ..*context.settings
    };
    let context = WalkContext {
        settings: &settings,
        cull: None,
        ..*context
    };
    let content_offset = layer.content_offset();
    let mut has_pixel_sensitive_subtree = context.settings.wants_pixel_sensitive
        && (layer.own_draw_facts().pixel_sensitive
            || (is_window_scene && pending.is_none() && layer_has_pixel_sensitive_subtree(layer)));
    let snap = LeafSnap::for_layer(layer, ContentMotion::from(context.translated));
    for entry in layer.entries() {
        let child = match entry {
            LayerEntry::OwnedLeaf(leaf) => {
                has_pixel_sensitive_subtree |= collect_owned_leaf(
                    layer,
                    leaf,
                    (layer.content_offset(), layer.store().items(layer.id())),
                    (&context, snap),
                    out,
                );
                continue;
            }
            LayerEntry::Item(child) => child,
        };
        has_pixel_sensitive_subtree |= match child {
            ItemRef::Layer(child_layer) => {
                if let Some((draw, view)) = pending.take_if(|_| child_layer.has_space()) {
                    collect_seen_surfaces(&draw, view, motion, &context, out);
                }
                !(in_space && child_layer.graphics_layer().space.is_some())
                    && collect_child(child_layer, motion, (&context, None), out)
            }
            ItemRef::Leaf(inline) => collect_inline(inline, content_offset, &context, out),
            ItemRef::Draw(_) | ItemRef::Text(_) | ItemRef::Run(_) | ItemRef::Shape(_) => {
                push_content(out.bank(), child, content);
                false
            }
        };
    }
    has_pixel_sensitive_subtree
}

/// Collects each surface the eye of the scene `draw` sees, for its 3D pass,
// placed where the eye sees it: a layer drawn on several meshes once, with
// all of them.
fn collect_seen_surfaces(
    draw: &Arc<SceneDraw>,
    view: EyeView<'_>,
    motion: &mut LayerMotion,
    context: &WalkContext<'_>,
    out: &mut SceneWriter<'_, '_>,
) {
    let mesh_child = |seen: SeenSurface<'_>| MeshChild {
        scene: Arc::clone(draw),
        surface: seen.surface,
        content: seen.content,
        seen: seen.seen,
    };
    let mut surfaces = view.surfaces.into_iter();
    while let Some(owner) = surfaces.next() {
        let layer = owner.layer;
        let more = surfaces
            .as_slice()
            .iter()
            .take_while(|next| next.mesh != 0)
            .count();
        let mut meshes = SmallVec::with_capacity(1 + more);
        meshes.push(mesh_child(owner));
        meshes.extend(surfaces.by_ref().take(more).map(mesh_child));
        collect_isolated_child(
            &Visit::of(layer),
            motion,
            context,
            Some(Arc::new(meshes)),
            out,
        );
    }
}
