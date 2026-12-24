//! A scene's surfaces as its eye sees them, far ones first: this renderer
//! keeps no depth between them.

use cranpose_core::RecordId;
use cranpose_render_common::{
    graph::ProjectiveTransform,
    scene_store::LayerRef,
    space::{eye_scene, layer_bounds, scene_of, visit_surface_layers},
};
use cranpose_ui_graphics::{
    BlendMode, ImageSampling, Rect,
    space::{
        LayerPicture, MeshPainter, MeshPicture, PictureFrame, ScenePlace, SeenAs, SurfaceLayer,
    },
};

use super::{
    ContentStyle, LayerPixels, RasterTraversalContext, Reuse, flush_copies,
    populate_draws_from_graph,
};
use crate::{
    item_clip::ItemClip,
    scene::{ImageDraw, ImagePlace, RasterScene, Subtree},
};

// Draws the surfaces of the scene that `layer` shows, which `to_device` puts
// on the device and `visual_clip` cuts there.
//
// Out of line: only layers in 3D space enter it, so 2D frames keep the hot
// traversal function (`populate_draws_from_graph`) compact in IRAM.
#[cold]
#[inline(never)]
pub(super) fn push_seen_surfaces(
    layer: LayerRef<'_>,
    scene: &mut RasterScene,
    context: &RasterTraversalContext<'_>,
    (to_device, visual_clip): (&ProjectiveTransform, Option<Rect>),
    content_style: &ContentStyle,
    reuse: &mut Option<Reuse<'_>>,
) {
    let (Some(painter), Some(shown)) = (MeshPainter::linked(), scene_of(layer)) else {
        return;
    };
    // The scene fills its layer's bounds.
    let bounds = layer_bounds(layer);
    let place = ScenePlace {
        bounds,
        to_device,
        clip: visual_clip,
        scale: context.light.scale(),
    };
    let Some(eye) = painter.eye(&shown.camera, &place) else {
        return;
    };
    flush_copies(reuse, scene);
    // A scene within this one puts its surfaces after these and takes them
    // all out again.
    let first = scene.seen.len();
    let mut seen = std::mem::take(&mut scene.seen);
    visit_surface_layers(eye_scene(layer), &mut |found| {
        painter.see(
            &eye,
            &SurfaceLayer {
                number: found.layer.id().index(),
                surfaces: found.surfaces,
                frame: found.frame,
                content: found.content,
                to_parent: found.to_parent,
            },
            &mut |frame| picture_of(found.layer, frame, context, scene),
            &mut seen,
        );
    });
    painter.far_last(&mut seen[first..]);
    scene.seen = seen;
    while scene.seen.len() > first
        && let Some(surface) = scene.seen.pop()
    {
        match surface.shows {
            SeenAs::Picture(place, picture) => scene.push_image(ImageDraw {
                rect: bounds,
                snap_anchor: None,
                image: picture.image().clone(),
                alpha: content_style.alpha,
                color_filter: content_style.color_filter.clone(),
                sampling: ImageSampling::Linear,
                clip: ItemClip::Rect(eye.clip()),
                blend_mode: BlendMode::SrcOver,
                src_rect: None,
                place: ImagePlace::OnMesh(place, picture),
            }),
            SeenAs::Flat(parent_transform) => {
                let Some(record) = RecordId::from_index(surface.layer) else {
                    continue;
                };
                populate_draws_from_graph(
                    Subtree::Layer(layer.store().layer(record)),
                    scene,
                    &RasterTraversalContext {
                        parent_transform: &parent_transform,
                        parent_content_style: content_style,
                        parent_visual_clip: visual_clip,
                        inherited_translated_snap_anchor: None,
                        inherited_translated_content_context: false,
                        diagnostics: context.diagnostics,
                        light: context.light,
                        same_as_before: false,
                        text: context.text,
                        surface_root: false,
                        in_space: true,
                    },
                    &mut None,
                );
            }
        }
    }
}

// The picture of `layer`: the one that the meshes of `scene` show, or showed
// before, while it draws the same, or a new one.
fn picture_of(
    layer: LayerRef<'_>,
    frame: &PictureFrame,
    context: &RasterTraversalContext<'_>,
    scene: &RasterScene,
) -> Option<LayerPicture> {
    let hash = layer.target_content_hash();
    let kept = |picture: &&MeshPicture| picture.is(hash, frame.size);
    let shown = scene.images.iter().filter_map(|draw| match &draw.place {
        ImagePlace::OnMesh(_, picture) => Some(picture),
        _ => None,
    });
    if let Some(picture) = scene.pictures.iter().chain(shown).find(kept) {
        return Some(LayerPicture::Kept(picture.clone()));
    }
    let drawn = LayerPixels {
        to_pixels: &frame.to_pixels,
        width: frame.width,
        height: frame.height,
        content_style: &ContentStyle::PLAIN,
        light: context.light,
        in_space: true,
    };
    let image = drawn.of(layer, context)?;
    Some(LayerPicture::New { image, hash })
}
