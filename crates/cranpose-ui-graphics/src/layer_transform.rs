use crate::{
    GraphicsLayer, Point, Rect,
    space::{LayerSpace, Mat4, MeshSurfaces, Scene3d},
    transform::{ProjectiveTransform, quad_bounds},
};

#[doc(hidden)]
#[inline]
pub fn layer_scale_x(layer: &GraphicsLayer) -> f32 {
    layer.scale * layer.scale_x
}

#[inline]
fn same_f32(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits()
}

#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphicsLayerDiff {
    Unchanged,
    AnimatingOnly,
    Full,
}

fn same_optional_effect_program(
    left: Option<&crate::RenderEffect>,
    right: Option<&crate::RenderEffect>,
) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(a), Some(b)) => a.same_program(b),
        _ => false,
    }
}

fn same_optional_effect_parameters(
    left: Option<&crate::RenderEffect>,
    right: Option<&crate::RenderEffect>,
) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(a), Some(b)) => a.same_parameters(b),
        _ => false,
    }
}

fn copy_optional_effect_parameters(
    target: &mut Option<crate::RenderEffect>,
    next: Option<&crate::RenderEffect>,
) {
    if let (Some(dst), Some(src)) = (target.as_mut(), next) {
        let _copied = dst.copy_parameters_from(src);
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "geometry.rs is at its line budget"
)]
impl GraphicsLayer {
    #[inline]
    fn same_animating_fields(&self, other: &Self) -> bool {
        same_f32(self.alpha, other.alpha)
            && same_f32(self.scale, other.scale)
            && same_f32(self.scale_x, other.scale_x)
            && same_f32(self.scale_y, other.scale_y)
            && same_f32(self.rotation_x, other.rotation_x)
            && same_f32(self.rotation_y, other.rotation_y)
            && same_f32(self.rotation_z, other.rotation_z)
            && same_f32(self.camera_distance, other.camera_distance)
            && same_f32(
                self.transform_origin.pivot_fraction_x,
                other.transform_origin.pivot_fraction_x,
            )
            && same_f32(
                self.transform_origin.pivot_fraction_y,
                other.transform_origin.pivot_fraction_y,
            )
            && same_f32(self.translation_x, other.translation_x)
            && same_f32(self.translation_y, other.translation_y)
            && same_optional_effect_parameters(
                self.render_effect.as_ref(),
                other.render_effect.as_ref(),
            )
            && same_optional_effect_parameters(
                self.backdrop_effect.as_ref(),
                other.backdrop_effect.as_ref(),
            )
    }

    #[inline]
    fn same_static_fields(&self, other: &Self) -> bool {
        let Self {
            alpha: _,
            scale: _,
            scale_x: _,
            scale_y: _,
            rotation_x: _,
            rotation_y: _,
            rotation_z: _,
            camera_distance: _,
            transform_origin: _,
            translation_x: _,
            translation_y: _,
            space,
            shadow_elevation,
            ambient_shadow_color,
            spot_shadow_color,
            shape,
            clip,
            compositing_strategy,
            blend_mode,
            color_filter,
            render_effect,
            backdrop_effect,
        } = self;
        *space == other.space
            && same_f32(*shadow_elevation, other.shadow_elevation)
            && *ambient_shadow_color == other.ambient_shadow_color
            && *spot_shadow_color == other.spot_shadow_color
            && *shape == other.shape
            && *clip == other.clip
            && *compositing_strategy == other.compositing_strategy
            && *blend_mode == other.blend_mode
            && *color_filter == other.color_filter
            && same_optional_effect_program(render_effect.as_ref(), other.render_effect.as_ref())
            && same_optional_effect_program(
                backdrop_effect.as_ref(),
                other.backdrop_effect.as_ref(),
            )
    }

    /// Copies animating transform, opacity, and matching render/backdrop effect
    /// parameter bytes from `next` without replacing static layer identity.
    #[doc(hidden)]
    pub fn copy_animating_fields_from(&mut self, next: &Self) {
        self.alpha = next.alpha;
        self.scale = next.scale;
        self.scale_x = next.scale_x;
        self.scale_y = next.scale_y;
        self.rotation_x = next.rotation_x;
        self.rotation_y = next.rotation_y;
        self.rotation_z = next.rotation_z;
        self.camera_distance = next.camera_distance;
        self.transform_origin = next.transform_origin;
        self.translation_x = next.translation_x;
        self.translation_y = next.translation_y;
        copy_optional_effect_parameters(&mut self.render_effect, next.render_effect.as_ref());
        copy_optional_effect_parameters(&mut self.backdrop_effect, next.backdrop_effect.as_ref());
    }

    #[doc(hidden)]
    #[inline(never)]
    pub fn diff_kind(&self, other: &Self) -> GraphicsLayerDiff {
        if !self.same_static_fields(other) {
            return GraphicsLayerDiff::Full;
        }
        if self.same_animating_fields(other) {
            GraphicsLayerDiff::Unchanged
        } else {
            GraphicsLayerDiff::AnimatingOnly
        }
    }
}

impl PartialEq for GraphicsLayer {
    fn eq(&self, other: &Self) -> bool {
        self.diff_kind(other) == GraphicsLayerDiff::Unchanged
    }
}

#[doc(hidden)]
#[inline]
pub fn layer_scale_y(layer: &GraphicsLayer) -> f32 {
    layer.scale * layer.scale_y
}

/// Returns the smaller of the layer's horizontal and vertical scales, as a
/// size: a mirrored axis has a negative scale, and its size stays positive.
pub fn layer_uniform_scale(layer: &GraphicsLayer) -> f32 {
    layer_scale_x(layer).abs().min(layer_scale_y(layer).abs())
}

#[doc(hidden)]
#[inline]
pub fn layer_affine_is_identity(layer: &GraphicsLayer) -> bool {
    layer.scale == 1.0
        && layer.scale_x == 1.0
        && layer.scale_y == 1.0
        && layer.translation_x == 0.0
        && layer.translation_y == 0.0
}

/// Scales and translates a rectangle around the layer's transform origin.
pub fn apply_layer_affine_to_rect(rect: Rect, layer_bounds: Rect, layer: &GraphicsLayer) -> Rect {
    if layer_affine_is_identity(layer) {
        return rect;
    }
    let scale_x = layer_scale_x(layer);
    let scale_y = layer_scale_y(layer);
    let (pivot_x, pivot_y) = layer_rotation_pivot(layer_bounds, layer);
    Rect {
        x: pivot_x + (rect.x - pivot_x) * scale_x + layer.translation_x,
        y: pivot_y + (rect.y - pivot_y) * scale_y + layer.translation_y,
        width: rect.width * scale_x,
        height: rect.height * scale_y,
    }
}

/// Point counterpart of [`apply_layer_affine_to_rect`]: scale about the layer
/// pivot, then translate. Rotation/perspective are deliberately excluded — the
/// affine space is the one SDF shapes are evaluated in, with rotation carried
/// by the deformed quad instead.
pub fn apply_layer_affine_to_point(
    point: Point,
    layer_bounds: Rect,
    layer: &GraphicsLayer,
) -> Point {
    if layer_affine_is_identity(layer) {
        return point;
    }
    let (pivot_x, pivot_y) = layer_rotation_pivot(layer_bounds, layer);
    Point::new(
        pivot_x + (point.x - pivot_x) * layer_scale_x(layer) + layer.translation_x,
        pivot_y + (point.y - pivot_y) * layer_scale_y(layer) + layer.translation_y,
    )
}

fn layer_rotation_pivot(layer_bounds: Rect, layer: &GraphicsLayer) -> (f32, f32) {
    (
        layer_bounds.x + layer_bounds.width * layer.transform_origin.pivot_fraction_x,
        layer_bounds.y + layer_bounds.height * layer.transform_origin.pivot_fraction_y,
    )
}

#[doc(hidden)]
#[inline]
pub fn layer_scales_or_rotates(layer: &GraphicsLayer) -> bool {
    layer_scale_x(layer) != 1.0 || layer_scale_y(layer) != 1.0 || layer_has_rotation(layer)
}

#[inline]
fn layer_has_rotation(layer: &GraphicsLayer) -> bool {
    layer.rotation_x.abs() > f32::EPSILON
        || layer.rotation_y.abs() > f32::EPSILON
        || layer.rotation_z.abs() > f32::EPSILON
}

fn rotation_axes(layer: &GraphicsLayer) -> [[f32; 3]; 2] {
    let (sin_x, cos_x) = layer.rotation_x.to_radians().sin_cos();
    let (sin_y, cos_y) = layer.rotation_y.to_radians().sin_cos();
    let (sin_z, cos_z) = layer.rotation_z.to_radians().sin_cos();
    [
        [cos_z * cos_y, sin_z * cos_y, -sin_y],
        [
            cos_z * sin_x * sin_y - sin_z * cos_x,
            sin_z * sin_x * sin_y + cos_z * cos_x,
            sin_x * cos_y,
        ],
    ]
}

fn camera_distance(layer: &GraphicsLayer) -> f32 {
    const CAMERA_DISTANCE_SCALE: f32 = 72.0;
    (layer.camera_distance * CAMERA_DISTANCE_SCALE).max(1.0)
}

fn apply_rotation_and_perspective(
    point: [f32; 2],
    pivot: (f32, f32),
    layer: &GraphicsLayer,
) -> [f32; 2] {
    if !layer_has_rotation(layer) {
        return point;
    }
    let (x, y) = (point[0] - pivot.0, point[1] - pivot.1);
    let [x_axis, y_axis] = rotation_axes(layer);
    let turned_x = x * x_axis[0] + y * y_axis[0];
    let turned_y = x * x_axis[1] + y * y_axis[1];
    let turned_z = x * x_axis[2] + y * y_axis[2];
    let camera_distance = camera_distance(layer);
    let perspective = camera_distance / (camera_distance - turned_z).max(1.0);
    [
        pivot.0 + turned_x * perspective,
        pivot.1 + turned_y * perspective,
    ]
}

fn apply_layer_to_point(point: [f32; 2], pivot: (f32, f32), layer: &GraphicsLayer) -> [f32; 2] {
    let scaled = [
        pivot.0 + (point[0] - pivot.0) * layer_scale_x(layer),
        pivot.1 + (point[1] - pivot.1) * layer_scale_y(layer),
    ];
    let rotated = apply_rotation_and_perspective(scaled, pivot, layer);
    [
        rotated[0] + layer.translation_x,
        rotated[1] + layer.translation_y,
    ]
}

/// Transforms a rectangle's four corners through scale, rotation and perspective.
#[inline]
pub fn apply_layer_to_quad(rect: Rect, layer_bounds: Rect, layer: &GraphicsLayer) -> [[f32; 2]; 4] {
    let quad = rect_corners(rect);
    if layer_affine_is_identity(layer) && !layer_has_rotation(layer) {
        return quad;
    }
    let pivot = layer_rotation_pivot(layer_bounds, layer);
    quad.map(|point| apply_layer_to_point(point, pivot, layer))
}

/// The axis-aligned bounds of the four corners of `rect`: each size is the
/// distance between two corners, with the rounding of their positions.
///
/// ```
/// use cranpose_ui_graphics::{Rect, layer_transform::corner_bounds};
///
/// let rect = Rect {
///     x: 4.0,
///     y: 2.0,
///     width: 10.0,
///     height: 6.0,
/// };
/// assert_eq!(corner_bounds(rect), rect);
/// ```
#[inline]
pub fn corner_bounds(rect: Rect) -> Rect {
    let Rect {
        x,
        y,
        width,
        height,
    } = rect;
    // The bounds from the far corner are those of `quad_bounds` for a finite
    // rect that does not run backwards.
    if width >= 0.0 && height >= 0.0 && crate::float::all_finite([x, y, width, height]) {
        return Rect {
            x,
            y,
            width: (x + width) - x,
            height: (y + height) - y,
        };
    }
    quad_bounds(rect_corners(rect))
}

fn rect_corners(rect: Rect) -> [[f32; 2]; 4] {
    [
        [rect.x, rect.y],
        [rect.x + rect.width, rect.y],
        [rect.x, rect.y + rect.height],
        [rect.x + rect.width, rect.y + rect.height],
    ]
}

/// Returns the axis-aligned bounds after the complete layer transform.
#[inline]
pub fn apply_layer_to_rect(rect: Rect, layer_bounds: Rect, layer: &GraphicsLayer) -> Rect {
    if layer_affine_is_identity(layer) && !layer_has_rotation(layer) {
        return corner_bounds(rect);
    }
    quad_bounds(apply_layer_to_quad(rect, layer_bounds, layer))
}

/// Combines a graphics layer with the node's placement in its parent.
pub fn layer_transform_to_parent(
    local_bounds: Rect,
    placement: Point,
    layer: &GraphicsLayer,
) -> ProjectiveTransform {
    if !layer_scales_or_rotates(layer) {
        return ProjectiveTransform::translation(
            placement.x + layer.translation_x,
            placement.y + layer.translation_y,
        );
    }
    let (pivot_x, pivot_y) = layer_rotation_pivot(local_bounds, layer);
    let [x_axis, y_axis] = rotation_axes(layer);
    let (scale_x, scale_y) = (layer_scale_x(layer), layer_scale_y(layer));
    let camera_distance = camera_distance(layer);
    let turn = ProjectiveTransform::from_homogeneous([
        [x_axis[0] * scale_x, y_axis[0] * scale_y, 0.0],
        [x_axis[1] * scale_x, y_axis[1] * scale_y, 0.0],
        [
            -x_axis[2] * scale_x / camera_distance,
            -y_axis[2] * scale_y / camera_distance,
            1.0,
        ],
    ]);
    let placed = ProjectiveTransform::translation(-pivot_x, -pivot_y)
        .then(turn)
        .then(ProjectiveTransform::translation(pivot_x, pivot_y))
        .then(ProjectiveTransform::translation(
            placement.x + layer.translation_x,
            placement.y + layer.translation_y,
        ));
    ProjectiveTransform::from_homogeneous(placed.matrix())
}

/// Extends an ancestor mapping from untransformed layout coordinates to window
/// coordinates with this node's graphics layer. `origin` and `bounds` describe
/// the node before any ancestor transforms; `bounds` is relative to `origin`.
#[inline]
pub fn layer_transform_to_window(
    parent: ProjectiveTransform,
    origin: Point,
    bounds: Rect,
    layer: &GraphicsLayer,
) -> ProjectiveTransform {
    if layer_affine_is_identity(layer) && !layer_has_rotation(layer) {
        return parent;
    }
    let bounds = Rect {
        x: bounds.x + origin.x,
        y: bounds.y + origin.y,
        ..bounds
    };
    layer_transform_to_parent(bounds, Point::default(), layer).then(parent)
}

/// [`layer_transform_to_window`] where the ancestors' mapping may be absent:
/// `None` from a mesh surface down, as the window shows a surface's content
/// through its scene's camera, not where it is laid out.
#[inline]
pub fn laid_out_transform_to_window(
    parent: Option<ProjectiveTransform>,
    origin: Point,
    bounds: Rect,
    layer: &GraphicsLayer,
) -> Option<ProjectiveTransform> {
    if matches!(layer.space.as_deref(), Some(LayerSpace::Surface(_))) {
        return None;
    }
    parent.map(|parent| layer_transform_to_window(parent, origin, bounds, layer))
}

/// The scene a layer's graphics layer shows, or `None` for a layer that
/// shows none.
pub fn layer_scene(layer: &GraphicsLayer) -> Option<&Scene3d> {
    match layer.space.as_deref()? {
        LayerSpace::Scene(scene) => Some(scene),
        LayerSpace::Surface(_) | LayerSpace::Transform(_) => None,
    }
}

/// The meshes a layer's graphics layer draws its content on, or `None` for
/// a layer drawn flat.
pub fn layer_surface(layer: &GraphicsLayer) -> Option<&MeshSurfaces> {
    match layer.space.as_deref()? {
        LayerSpace::Surface(surface) => Some(surface),
        LayerSpace::Scene(_) | LayerSpace::Transform(_) => None,
    }
}

/// The move a layer's graphics layer gives the 3D frames beneath it, or
/// `None` for none.
pub fn layer_transform3d(layer: &GraphicsLayer) -> Option<&Mat4> {
    match layer.space.as_deref()? {
        LayerSpace::Transform(transform) => Some(transform),
        LayerSpace::Scene(_) | LayerSpace::Surface(_) => None,
    }
}
