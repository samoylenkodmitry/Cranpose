//! Meshes for a renderer without a GPU, linked only into an app that makes a
//! [`MeshSurfaces`]: every web page carries such a renderer, and most show no
//! mesh.

use std::{ops::Range, sync::OnceLock};

use super::{
    Camera, LayerPicture, Mat4, Material, MeshPicture, MeshPlace, MeshSurface, MeshSurfaces,
    mesh_rows::{PaintRow, paint_rows},
};
use crate::{ProjectiveTransform, Rect, Size, shared_sort, whole};

/// The eye that a scene shows its space to, from [`MeshPainter::eye`].
pub struct SceneEye<'a> {
    camera: &'a Camera,
    // The size of the scene's layer, which the camera fills.
    size: Size,
    // Maps the scene's own coordinates, from its top left, to the device.
    to_device: ProjectiveTransform,
    // The device pixels in which the scene shows.
    clip: Rect,
    // The pixels of a picture for a unit of the layer that it shows.
    scale: f32,
}

/// A mesh with a layer on it, as the eye sees it.
pub struct SeenMesh {
    // How far the mesh's middle lies from the eye.
    depth: f32,
    /// The number that the renderer gave the layer.
    pub layer: usize,
    /// Where the mesh lies on the device and what lands there.
    pub shows: SeenAs,
}

/// How a layer lands on the device from a mesh.
pub enum SeenAs {
    /// The layer's one mesh is flat, so all it draws goes through this map,
    /// from its parent's coordinates to the device.
    Flat(ProjectiveTransform),
    /// The mesh shows a picture of the layer.
    Picture(MeshPlace, MeshPicture),
}

/// Draws pictures on meshes, as a [`Camera`] shows them, for a renderer
/// without a GPU.
pub struct MeshPainter {
    eye: OpenEye,
    see: See,
    far_last: fn(&mut [SeenMesh]),
    paint: Paint,
}

type OpenEye = for<'a> fn(&'a Camera, &ScenePlace<'_>) -> Option<SceneEye<'a>>;
type See = fn(
    &SceneEye<'_>,
    &SurfaceLayer<'_>,
    &mut dyn FnMut(&PictureFrame) -> Option<LayerPicture>,
    &mut Vec<SeenMesh>,
);
type Paint = fn(&MeshPlace, &MeshPicture, (Range<i32>, Range<i32>), &mut PaintRow<'_>);

/// Where a scene's layer lies on the device.
pub struct ScenePlace<'a> {
    /// The layer's own bounds.
    pub bounds: Rect,
    /// Maps the layer's coordinates to the device.
    pub to_device: &'a ProjectiveTransform,
    /// The device pixels in which the layer shows; `None` for all.
    pub clip: Option<Rect>,
    /// The pixels of the device for a unit of the window.
    pub scale: f32,
}

/// The pixels that a layer draws into, for the meshes that show it.
pub struct PictureFrame {
    /// Maps the layer's coordinates to the pixels.
    pub to_pixels: ProjectiveTransform,
    /// The width in pixels.
    pub width: u32,
    /// The height in pixels.
    pub height: u32,
    /// How many of the pixels the layer covers.
    pub size: Size,
}

/// A layer on meshes.
pub struct SurfaceLayer<'a> {
    /// The number by which the renderer knows the layer.
    pub number: usize,
    /// The meshes.
    pub surfaces: &'a MeshSurfaces,
    /// The frame in which they lie, in the scene's space.
    pub frame: &'a Mat4,
    /// The layer's own bounds, which the meshes show.
    pub content: Rect,
    /// Maps the layer's coordinates to its parent's.
    pub to_parent: &'a ProjectiveTransform,
}

static LINKED: OnceLock<MeshPainter> = OnceLock::new();

impl MeshPainter {
    /// The painter, once the app made a [`MeshSurfaces`].
    pub fn linked() -> Option<&'static Self> {
        LINKED.get()
    }

    // The one place that names the functions, so that nothing else links
    // them.
    #[inline]
    pub(super) fn link() {
        LINKED.get_or_init(|| Self {
            eye: open_eye,
            see,
            far_last,
            paint: paint_rows,
        });
    }

    /// The eye of `camera`, whose scene lies at `place`; `None` where nothing
    /// of the scene shows.
    pub fn eye<'a>(&self, camera: &'a Camera, place: &ScenePlace<'_>) -> Option<SceneEye<'a>> {
        (self.eye)(camera, place)
    }

    /// Adds the meshes of `layer` that `eye` sees to `seen`. `picture` gives
    /// the layer's picture, for the layers that need one.
    pub fn see(
        &self,
        eye: &SceneEye<'_>,
        layer: &SurfaceLayer<'_>,
        picture: &mut dyn FnMut(&PictureFrame) -> Option<LayerPicture>,
        seen: &mut Vec<SeenMesh>,
    ) {
        (self.see)(eye, layer, picture, seen);
    }

    /// Puts the farthest mesh last, and of those as far as each other the
    /// first.
    pub fn far_last(&self, seen: &mut [SeenMesh]) {
        (self.far_last)(seen);
    }

    /// Gives `paint_row` the pixels of `picture` on the mesh at `place`, a
    /// few of a row at a time: the row, the columns and their colours,
    /// straight alpha. Only the pixels in the columns and rows of `clip`
    /// come.
    pub fn paint(
        &self,
        place: &MeshPlace,
        picture: &MeshPicture,
        clip: (Range<i32>, Range<i32>),
        paint_row: &mut PaintRow<'_>,
    ) {
        (self.paint)(place, picture, clip, paint_row);
    }
}

fn far_last(seen: &mut [SeenMesh]) {
    seen.reverse();
    shared_sort::sort_by(seen, |a, b| a.depth.total_cmp(&b.depth));
}

fn open_eye<'a>(camera: &'a Camera, place: &ScenePlace<'_>) -> Option<SceneEye<'a>> {
    let (bounds, to_device) = (place.bounds, *place.to_device);
    let shown = to_device.bounds_for_rect(bounds);
    Some(SceneEye {
        camera,
        size: bounds.size(),
        to_device: ProjectiveTransform::translation(bounds.x, bounds.y).then(to_device),
        clip: match place.clip {
            Some(clip) => clip.intersect(shown)?,
            None => shown,
        },
        scale: place.scale,
    })
}

impl PictureFrame {
    // The widest and tallest picture, in pixels.
    const MOST: f32 = 4096.0;

    // The pixels for a layer of `bounds` at `scale` pixels a unit.
    fn of(bounds: Rect, scale: f32) -> Option<Self> {
        let scale = scale.min(Self::MOST / bounds.width.max(bounds.height));
        let size = Size::new(bounds.width * scale, bounds.height * scale);
        let [width, height] = [size.width, size.height].map(|side| {
            let pixels = whole::ceil(side);
            (pixels.is_finite() && pixels >= 1.0)
                .then(|| whole::to_i32(pixels.min(Self::MOST)).unsigned_abs())
        });
        Some(Self {
            to_pixels: ProjectiveTransform::translation(-bounds.x, -bounds.y)
                .then(ProjectiveTransform::uniform_scale(scale)),
            width: width?,
            height: height?,
            size,
        })
    }
}

fn see(
    eye: &SceneEye<'_>,
    layer: &SurfaceLayer<'_>,
    picture: &mut dyn FnMut(&PictureFrame) -> Option<LayerPicture>,
    seen: &mut Vec<SeenMesh>,
) {
    if is_one_quad(layer.surfaces) {
        seen.extend(eye.flat(layer));
        return;
    }
    let mut shown = None;
    for surface in layer.surfaces.iter() {
        // A shader finds these shapes and their light.
        if matches!(
            surface.material,
            Material::Volume(_) | Material::ShadedGlow(_)
        ) {
            continue;
        }
        let place = MeshPlace::seen_by(
            eye.camera,
            eye.size,
            eye.to_device,
            (&surface.mesh, &surface.transform.then(layer.frame)),
        );
        if place.reach().intersect(eye.clip).is_none() {
            continue;
        }
        let Some(shown) = shown.get_or_insert_with(|| {
            let frame = PictureFrame::of(layer.content, eye.scale)?;
            Some(MeshPicture::of(picture(&frame)?, frame.size))
        }) else {
            return;
        };
        seen.push(SeenMesh {
            depth: eye.depth_of(surface, layer.frame),
            layer: layer.number,
            shows: SeenAs::Picture(place, shown.clone()),
        });
    }
}

// Whether a layer's one mesh is a flat quad, on which its items draw as they
// are.
fn is_one_quad(surfaces: &MeshSurfaces) -> bool {
    let mesh = &surfaces.owner().mesh;
    surfaces.iter().nth(1).is_none() && mesh.indices().len() <= 6 && mesh.has_flat_texture_plane()
}

impl SceneEye<'_> {
    /// The device pixels in which the scene shows.
    pub fn clip(&self) -> Rect {
        self.clip
    }

    fn depth_of(&self, surface: &MeshSurface, frame: &Mat4) -> f32 {
        let (low, high) = surface.mesh.bounds();
        let middle = surface.transform.transform_point(low.lerp(high, 0.5));
        let middle = frame.transform_point(middle);
        self.camera.view.transform_point(middle).z
    }

    // `layer` on the plane of its first mesh.
    fn flat(&self, layer: &SurfaceLayer<'_>) -> Option<SeenMesh> {
        let (surface, content) = (layer.surfaces.owner(), layer.content);
        let shown = surface.placed_by(layer.frame).content_transform(
            self.camera,
            self.size,
            content.size(),
        )?;
        Some(SeenMesh {
            depth: self.depth_of(surface, layer.frame),
            layer: layer.number,
            shows: SeenAs::Flat(
                layer.to_parent.inverse()?.then(
                    ProjectiveTransform::translation(-content.x, -content.y)
                        .then(shown)
                        .then(self.to_device),
                ),
            ),
        })
    }
}
