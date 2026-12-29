//! Where the scenes a window shows put their 3D layers, as one map that
//! drawing, picking, window geometry and the eye's walking all read.
//!
//! Inside a scene, a layer takes its 3D frame from its parent's: its place in
//! the parent's layout, turned into 3D on the parent's plane. A mesh surface
//! places its mesh in that frame and its children's frames in its content; a
//! 3D transform moves the frames beneath it; a scene opens a space of its
//! own, behind a doorway at its layer's bounds. The window's eye stands in
//! one of these spaces and sees the others through the doorways that show on
//! screen, as deep as they show.
//!
//! A scene and a mesh surface each cover their layer's bounds, as a Compose
//! graphics layer covers the coordinator after it: a modifier before them,
//! as a padding or a size the parent does not hold, moves or sizes them
//! apart from their node.

use std::sync::Arc;

use cranpose_core::NodeId;
use cranpose_ui_graphics::{
    Rect, Size,
    space::{Camera, EyeWorld, LayerSpace, Light, Mat4, MeshSurface, MeshSurfaces, Scene3d, Vec3},
};

use crate::{graph::ProjectiveTransform, scene_store::LayerRef};

const BACK_THROUGH_DOORWAY: f32 = 1.0e-4;

const SMALLEST_OPENING: f32 = 0.25;

/// How near the eye a doorway still opens, as a fraction of the distance of
/// the camera's near plane: a renderer shows the part of a doorway between
/// this depth and the near plane on the near plane, so an eye that steps
/// into a doorway keeps seeing through it.
pub const DOORWAY_NEAR: f32 = 1.0 / 1024.0;

/// A space a scene opens.
pub struct Cell<'a> {
    /// The scene's layer.
    pub layer: LayerRef<'a>,
    /// The scene.
    pub scene: &'a Scene3d,
    /// The space its doorway lies in; `None` for the window's scene.
    pub parent: Option<usize>,
    /// The surface of the parent space whose content holds the doorway, by
    /// its number among the tree's surfaces, and the doorway's rect in that
    /// content, when the doorway lies flat in it. Of a layer drawn on several
    /// meshes, it is the owner's.
    pub hole: Option<(usize, Rect)>,
    /// Places the unit square on the doorway in the parent space, the space
    /// lying beyond it along its z; the identity for the window's scene.
    pub doorway: Mat4,
    /// Maps the space into its parent's.
    pub to_parent: Mat4,
}

/// A mesh surface placed in its space.
pub struct Placed<'a> {
    /// The surface's layer.
    pub layer: LayerRef<'a>,
    /// The surface, its mesh placed in its space.
    pub surface: MeshSurface,
    /// Which of the layer's meshes it is: 0 for the owner, which places the
    /// layer's children and its window geometry.
    pub mesh: usize,
    /// Its space.
    pub cell: usize,
    /// The rect of its content in its layer: the layer's bounds, which the
    /// mesh's texture spans.
    pub content: Rect,
}

type Host = (usize, ProjectiveTransform);

/// The spaces of a window's scene and the scenes behind its doorways, and
/// their mesh surfaces, in the order the composition holds them.
pub struct SpaceTree<'a> {
    /// The spaces; the first is the window scene's own.
    pub cells: Vec<Cell<'a>>,
    /// The mesh surfaces, in draw order; the meshes of one layer follow
    /// each other, its owner first.
    pub surfaces: Vec<Placed<'a>>,
}

/// Where the window's eye stands, with its camera, and what it sees from
/// there: the spaces it sees through doorways and their surfaces, all in
/// the coordinates of the space it stands in.
pub struct EyeView<'a> {
    /// The eye's camera.
    pub camera: Camera,
    /// The size of the window scene's layer bounds, which the camera fills.
    pub size: Size,
    /// The space the eye stands in, by its number in the tree.
    pub cell: usize,
    /// The spaces the eye sees: its own first, then each through the
    /// doorway it shows through, before the spaces seen through it.
    pub seen: Vec<SeenSpace>,
    /// The surfaces of the spaces it sees, in draw order; the meshes of one
    /// layer follow each other, its owner first.
    pub surfaces: Vec<SeenSurface<'a>>,
}

/// A space the eye sees.
pub struct SeenSpace {
    /// The space, by its number in the tree.
    pub cell: usize,
    /// The seen space whose doorway it shows through; `None` for the eye's
    /// own.
    pub through: Option<usize>,
    /// How many doorways deep it shows: 0 for the eye's own space. The
    /// stencil that marks where each doorway opens counts them in eight
    /// bits, so the eye sees no deeper than 255.
    pub depth: u8,
    /// Maps the space into the eye's.
    pub to_eye: Mat4,
    /// The space's light, in the eye's space.
    pub light: Option<Light>,
    /// The doorway it shows through; `None` for the eye's own space.
    pub door: Option<SeenDoor>,
}

/// A doorway as the eye sees through it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeenDoor {
    /// Places the unit square on the doorway, in the eye's space.
    pub quad: Mat4,
    /// Which way along the quad's z points away from the eye: 1 or -1.
    pub away: f32,
    /// The plane past which the space behind the doorway shows, in the eye's
    /// space: a point `p` shows where `normal . p + offset >= 0`.
    pub clip: [f32; 4],
    /// The bounds of the doorway's opening on screen, within those of the
    /// doorways it shows through, in the window scene node's coordinates.
    pub opening: Rect,
}

/// A surface the eye sees.
pub struct SeenSurface<'a> {
    /// The surface's layer.
    pub layer: LayerRef<'a>,
    /// The surface, its mesh placed in the eye's space.
    pub surface: MeshSurface,
    /// Which of the layer's meshes it is, as [`Placed::mesh`].
    pub mesh: usize,
    /// The rect of its content in its layer, as [`Placed::content`].
    pub content: Rect,
    /// The seen space it lies in, by its number among [`EyeView::seen`].
    pub seen: usize,
}

// What a walk of a scene's layers keeps. The walk finds the 3D layers in order and the frame that
// each takes; the walker keeps what it needs of them.
trait Walker<'a> {
    // The scene layer `layer` opens a space, at `place` in the space it lies in: that space's
    // number, the layer's frame there and the surface whose content holds it. `None` for the
    // window's own scene. Returns the number of the new space, or `None` to leave it unwalked.
    fn open(
        &mut self,
        layer: LayerRef<'a>,
        scene: &'a Scene3d,
        place: Option<(usize, Mat4, Option<Host>)>,
    ) -> Option<usize>;

    // The mesh surfaces of `layer`, at `frame` in space `cell`. Returns the number of the first of
    // its meshes among those the walker keeps.
    fn surface(&mut self, layer: LayerOnMeshes<'a, '_>, cell: usize) -> usize;
}

// Walks the children of `layer`, which lies at `frame` in space `cell`.
fn walk<'a>(
    walker: &mut dyn Walker<'a>,
    layer: LayerRef<'a>,
    frame: &Mat4,
    (cell, host): (usize, Option<Host>),
) {
    for child in layer.children() {
        if !child.has_space() {
            continue;
        }
        let to_parent = child.transform_to_parent();
        let child_frame = embed_then(to_parent, frame);
        let child_host = host.map(|(surface, to_content)| (surface, to_parent.then(to_content)));
        match child.graphics_layer().space.as_deref() {
            Some(LayerSpace::Scene(scene)) => {
                let place = Some((cell, child_frame, child_host));
                if let Some(inner) = walker.open(child, scene, place) {
                    walk(walker, child, &Mat4::IDENTITY, (inner, None));
                }
            }
            Some(LayerSpace::Surface(surfaces)) => {
                let content = child.local_bounds();
                let surface = LayerOnMeshes {
                    layer: child,
                    surfaces,
                    frame: &child_frame,
                    to_parent: &to_parent,
                    content,
                };
                let index = walker.surface(surface, cell);
                if child.children().any(LayerRef::has_space) {
                    let owner = surfaces.owner().placed_by(&child_frame);
                    if let Some(to_scene) = owner.content_to_scene(content.size()) {
                        // The children lie in the layer, whose content starts at the corner of its
                        // bounds.
                        let to_content = ProjectiveTransform::translation(-content.x, -content.y);
                        walk(
                            walker,
                            child,
                            &embed_then(to_content, &to_scene),
                            (cell, Some((index, to_content))),
                        );
                    }
                }
            }
            Some(LayerSpace::Transform(transform)) => {
                walk(walker, child, &transform.then(&child_frame), (cell, None));
            }
            None => walk(walker, child, &child_frame, (cell, child_host)),
        }
    }
}

impl<'a> Walker<'a> for SpaceTree<'a> {
    fn open(
        &mut self,
        layer: LayerRef<'a>,
        scene: &'a Scene3d,
        place: Option<(usize, Mat4, Option<Host>)>,
    ) -> Option<usize> {
        let index = self.cells.len();
        let cell = match place {
            None => Cell {
                layer,
                scene,
                parent: None,
                hole: None,
                doorway: Mat4::IDENTITY,
                to_parent: Mat4::IDENTITY,
            },
            Some((parent, frame, host)) => {
                let rect = layer.local_bounds();
                Cell {
                    layer,
                    scene,
                    parent: Some(parent),
                    hole: host
                        .map(|(surface, to_content)| (surface, to_content.bounds_for_rect(rect))),
                    doorway: Mat4::scaling(Vec3::new(rect.width, rect.height, 1.0))
                        .then(&Mat4::translation(Vec3::new(rect.x, rect.y, 0.0)))
                        .then(&frame),
                    to_parent: scene.camera.doorway(rect).then(&frame),
                }
            }
        };
        self.cells.push(cell);
        Some(index)
    }

    fn surface(&mut self, layer: LayerOnMeshes<'a, '_>, cell: usize) -> usize {
        let index = self.surfaces.len();
        for (mesh, surface) in layer.surfaces.iter().enumerate() {
            self.surfaces.push(Placed {
                layer: layer.layer,
                surface: surface.placed_by(layer.frame),
                mesh,
                cell,
                content: layer.content,
            });
        }
        index
    }
}

impl<'a> SpaceTree<'a> {
    /// The spaces and surfaces of the scene `scene_layer` shows; `None`
    /// when it shows none.
    pub fn of(scene_layer: LayerRef<'a>) -> Option<Self> {
        let scene = scene_of(scene_layer)?;
        let mut tree = Self {
            cells: Vec::new(),
            // One for each layer in 3D but the scene's own.
            surfaces: Vec::with_capacity(scene_layer.store().space_layers() - 1),
        };
        let index = tree.open(scene_layer, scene, None)?;
        walk(&mut tree, scene_layer, &Mat4::IDENTITY, (index, None));
        Some(tree)
    }

    /// Whether `layer` is one of the tree's scenes.
    pub fn holds_scene(&self, layer: LayerRef<'_>) -> bool {
        layer.node_id().is_some()
            && self
                .cells
                .iter()
                .any(|cell| cell.layer.node_id() == layer.node_id())
    }

    /// The space an eye that walked through the doorways of the scene nodes
    /// `path` stands in: as far along the path as its doorways still lead.
    pub fn cell_along(&self, path: &[usize]) -> usize {
        let mut cell = 0;
        for &node in path {
            let next = self.cells.iter().position(|inner| {
                inner.parent == Some(cell) && inner.layer.node_id() == Some(NodeId(node))
            });
            match next {
                Some(next) => cell = next,
                None => break,
            }
        }
        cell
    }

    /// Maps space `cell` into the window scene's.
    pub fn to_root(&self, cell: usize) -> Mat4 {
        let mut transform = Mat4::IDENTITY;
        let mut at = Some(cell);
        while let Some(index) = at {
            let cell = &self.cells[index];
            transform = transform.then(&cell.to_parent);
            at = cell.parent;
        }
        transform
    }
}

/// A mesh of a surface layer that [`visit_meshes`] found.
pub struct MeshVisit<'v> {
    /// The node whose layer carries the surface.
    pub node: Option<NodeId>,
    /// Which of the layer's meshes it is: 0 for the owner.
    pub mesh: usize,
    /// The surface as the layer's modifier gave it, with its own transform.
    pub surface: &'v MeshSurface,
    /// Maps the mesh's own space to the frame of the layer that the walk started from, through
    /// the surface's own transform.
    pub to_frame: Mat4,
}

/// A layer on meshes that a walk of a scene found.
#[derive(Clone, Copy)]
pub struct LayerOnMeshes<'a, 'v> {
    /// The layer.
    pub layer: LayerRef<'a>,
    /// Its meshes.
    pub surfaces: &'a MeshSurfaces,
    /// The frame in which they lie, in the scene's space.
    pub frame: &'v Mat4,
    /// Maps the layer's coordinates to its parent's.
    pub to_parent: &'v ProjectiveTransform,
    /// The layer's own bounds, which the meshes show.
    pub content: Rect,
}

type VisitSurfaces<'a, 'f> = &'f mut dyn FnMut(LayerOnMeshes<'a, '_>);

// Reports each surface layer of the walk's own space, and leaves the scenes inside it alone.
struct SurfaceLayers<'a, 'f> {
    visit: VisitSurfaces<'a, 'f>,
}

impl<'a> Walker<'a> for SurfaceLayers<'a, '_> {
    fn open(
        &mut self,
        _layer: LayerRef<'a>,
        _scene: &'a Scene3d,
        _place: Option<(usize, Mat4, Option<Host>)>,
    ) -> Option<usize> {
        None
    }

    fn surface(&mut self, layer: LayerOnMeshes<'a, '_>, _cell: usize) -> usize {
        (self.visit)(layer);
        0
    }
}

/// Visits each mesh of the surface layers under `layer`, in `layer`'s own frame, with no
/// allocation: the pick of a pointer that points along a ray reads them each frame. A scene
/// under `layer` opens a space of its own, which the visit leaves out.
pub fn visit_meshes(layer: LayerRef<'_>, visit: &mut dyn FnMut(&MeshVisit<'_>)) {
    visit_surface_layers(layer, &mut |layer| {
        for (mesh, surface) in layer.surfaces.iter().enumerate() {
            visit(&MeshVisit {
                node: layer.layer.node_id(),
                mesh,
                surface,
                to_frame: surface.transform.then(layer.frame),
            });
        }
    });
}

/// Visits the surface layers under `layer` as [`visit_meshes`] visits their meshes.
pub fn visit_surface_layers<'a>(layer: LayerRef<'a>, visit: VisitSurfaces<'a, '_>) {
    walk(
        &mut SurfaceLayers { visit },
        layer,
        &Mat4::IDENTITY,
        (0, None),
    );
}

/// The bounds of `layer`, out of line for a renderer's rare walks: the read holds a lookup that is
/// long where it is inlined.
#[inline(never)]
pub fn layer_bounds(layer: LayerRef<'_>) -> Rect {
    layer.local_bounds()
}

/// The scene in whose space the window's eye stands, when `layer` shows the
/// window's scene: that one, or the one behind the last of the doorways that
/// the eye walked through and that still lead on.
pub fn eye_scene(layer: LayerRef<'_>) -> LayerRef<'_> {
    let doorways = scene_of(layer)
        .and_then(|scene| scene.eye.as_ref())
        .map_or_default(|eye| &*eye.doorways);
    let mut stands_in = layer;
    for &node in doorways {
        let Some(next) = scene_behind(stands_in, NodeId(node)) else {
            break;
        };
        stands_in = next;
    }
    stands_in
}

// The scene of `node` that lies in the space of `layer`.
fn scene_behind(layer: LayerRef<'_>, node: NodeId) -> Option<LayerRef<'_>> {
    layer
        .children()
        .filter(|child| child.has_space())
        .find_map(|child| match scene_of(child) {
            Some(_) => (child.node_id() == Some(node)).then_some(child),
            None => scene_behind(child, node),
        })
}

/// The layer of the node `node` at or under `layer`.
pub fn layer_of_node(layer: LayerRef<'_>, node: NodeId) -> Option<LayerRef<'_>> {
    if layer.node_id() == Some(node) {
        return Some(layer);
    }
    layer
        .children()
        .find_map(|child| layer_of_node(child, node))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Through {
    Inward,
    Outward,
}

impl<'a> EyeView<'a> {
    /// What the window's eye sees of `tree`, the scene of a node of `size`:
    /// it stands where the window scene's [`Scene3d::eye`] says, and sees
    /// through each doorway whose opening shows on screen.
    pub fn of(tree: &SpaceTree<'a>, size: Size) -> Self {
        let root = tree.cells[0].scene;
        let cell = root
            .eye
            .as_ref()
            .map_or(0, |eye| tree.cell_along(&eye.doorways));
        let mut view = Self {
            camera: root.camera,
            size,
            cell,
            seen: vec![SeenSpace {
                cell,
                through: None,
                depth: 0,
                to_eye: Mat4::IDENTITY,
                light: tree.cells[cell].scene.light,
                door: None,
            }],
            surfaces: Vec::with_capacity(tree.surfaces.len()),
        };
        view.look_through(tree, (0, None), Rect::from_size(size));
        let mut seen_of = vec![None; tree.cells.len()];
        for (index, seen) in view.seen.iter().enumerate() {
            seen_of[seen.cell] = Some(index);
        }
        for placed in &tree.surfaces {
            let Some(seen) = seen_of[placed.cell] else {
                continue;
            };
            view.surfaces.push(SeenSurface {
                layer: placed.layer,
                surface: placed.surface.placed_by(&view.seen[seen].to_eye),
                mesh: placed.mesh,
                content: placed.content,
                seen,
            });
        }
        view
    }

    fn look_through(
        &mut self,
        tree: &SpaceTree<'a>,
        (seen, came_from): (usize, Option<usize>),
        opening: Rect,
    ) {
        let (cell, to_eye) = (self.seen[seen].cell, self.seen[seen].to_eye);
        for (inner, space) in tree.cells.iter().enumerate() {
            if space.parent != Some(cell) || Some(inner) == came_from {
                continue;
            }
            let inner_to_eye = space.to_parent.then(&to_eye);
            let quad = space.doorway.then(&to_eye);
            self.through(
                tree,
                (seen, inner, inner_to_eye),
                (quad, Through::Inward),
                opening,
            );
        }
        let space = &tree.cells[cell];
        if let Some(outer) = space.parent.filter(|outer| Some(*outer) != came_from)
            && let Some(from_parent) = space.to_parent.inverse()
        {
            let outer_to_eye = from_parent.then(&to_eye);
            let quad = space.doorway.then(&outer_to_eye);
            self.through(
                tree,
                (seen, outer, outer_to_eye),
                (quad, Through::Outward),
                opening,
            );
        }
    }

    fn through(
        &mut self,
        tree: &SpaceTree<'a>,
        (seen, cell, to_eye): (usize, usize, Mat4),
        (quad, through): (Mat4, Through),
        opening: Rect,
    ) {
        let Some(depth) = self.seen[seen].depth.checked_add(1) else {
            return;
        };
        let corner = quad.transform_point(Vec3::ZERO);
        let Some(normal) = quad.transform_vector(Vec3::new(0.0, 0.0, 1.0)).normalized() else {
            return;
        };
        let side = normal.dot(self.camera.eye() - corner);
        // A doorway opens one way: into its space from the side its z leaves,
        // and back out of it from the side its z points to.
        let (facing, away, clip) = match through {
            Through::Inward => (side < 0.0, 1.0, plane(normal, corner, 0.0)),
            Through::Outward => {
                let margin = BACK_THROUGH_DOORWAY * normal.dot(corner).abs().max(1.0);
                (side > 0.0, -1.0, plane(-normal, corner, margin))
            }
        };
        let shown = facing
            .then(|| self.opening(&quad))
            .flatten()
            .and_then(|shown| shown.intersect(opening))
            .filter(|shown| shown.width * shown.height >= SMALLEST_OPENING);
        let Some(shown) = shown else {
            return;
        };
        let light = tree.cells[cell].scene.light.map(|light| Light {
            direction: to_eye.transform_vector(light.direction),
            ..light
        });
        self.seen.push(SeenSpace {
            cell,
            through: Some(seen),
            depth,
            to_eye,
            light,
            door: Some(SeenDoor {
                quad,
                away,
                clip,
                opening: shown,
            }),
        });
        let index = self.seen.len() - 1;
        self.look_through(tree, (index, Some(self.seen[seen].cell)), shown);
    }

    fn opening(&self, quad: &Mat4) -> Option<Rect> {
        let to_camera = quad.then(&self.camera.view);
        let corners = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
            .map(|(u, v)| to_camera.transform_point(Vec3::new(u, v, 0.0)));
        let near = self.camera.near() * DOORWAY_NEAR;
        let (mut low, mut high) = (
            (f32::INFINITY, f32::INFINITY),
            (f32::NEG_INFINITY, f32::NEG_INFINITY),
        );
        let mut any = false;
        let mut show = |point: Vec3| {
            let scale = self.camera.focal_length / point.z;
            let (x, y) = (
                self.size.width * 0.5 + point.x * scale,
                self.size.height * 0.5 + point.y * scale,
            );
            low = (low.0.min(x), low.1.min(y));
            high = (high.0.max(x), high.1.max(y));
            any = true;
        };
        for (index, &from) in corners.iter().enumerate() {
            let to = corners[(index + 1) % corners.len()];
            if from.z >= near {
                show(from);
            }
            if (from.z >= near) != (to.z >= near) {
                show(from + (to - from) * ((near - from.z) / (to.z - from.z)));
            }
        }
        any.then_some(Rect {
            x: low.0,
            y: low.1,
            width: high.0 - low.0,
            height: high.1 - low.1,
        })
    }

    /// Fills `world` with what the eye can bump into and walk through: the
    /// space it stands in, the spaces one doorway from it, their solid
    /// surfaces and the doorways between them, in the eye's space.
    pub fn build_world(&self, tree: &SpaceTree<'_>, world: &mut EyeWorld) {
        if let Some(window_scene) = tree.cells[0].layer.node_id() {
            world.set_window_scene(window_scene.0);
        }
        let walked = tree.walked_to(self.cell);
        let base = world.add_space(Arc::clone(&walked), Mat4::IDENTITY);
        let mut spaces = vec![(self.cell, base, Mat4::IDENTITY)];
        let own = &tree.cells[self.cell];
        if let Some(outer) = own.parent
            && let Some(from_parent) = own.to_parent.inverse()
        {
            let path: Arc<[usize]> = Arc::from(&walked[..walked.len().saturating_sub(1)]);
            let index = world.add_space(path, from_parent);
            world.add_doorway((index, base), own.doorway.then(&from_parent));
            spaces.push((outer, index, from_parent));
        }
        for (inner, space) in tree.cells.iter().enumerate() {
            let (Some(cell), Some(node)) = (space.parent, space.layer.node_id()) else {
                continue;
            };
            if cell != self.cell {
                continue;
            }
            let path: Arc<[usize]> = walked.iter().copied().chain([node.0]).collect();
            let index = world.add_space(path, space.to_parent);
            world.add_doorway((base, index), space.doorway);
            spaces.push((inner, index, space.to_parent));
        }
        for (surface_index, placed) in tree.surfaces.iter().enumerate() {
            let Some(&(_, space, to_base)) =
                spaces.iter().find(|(cell, _, _)| *cell == placed.cell)
            else {
                continue;
            };
            if !placed.surface.solid {
                continue;
            }
            let holes = tree.cells.iter().filter_map(|cell| {
                cell.hole
                    .filter(|(host, _)| *host == surface_index)
                    .map(|(_, rect)| rect)
            });
            world.add_solid(
                (space, Arc::clone(&placed.surface.mesh)),
                placed.surface.transform.then(&to_base),
                (placed.content.size(), holes),
            );
        }
    }
}

impl SpaceTree<'_> {
    fn walked_to(&self, cell: usize) -> Arc<[usize]> {
        let mut path = Vec::new();
        let mut at = cell;
        while let Some(parent) = self.cells[at].parent {
            if let Some(node) = self.cells[at].layer.node_id() {
                path.push(node.0);
            }
            at = parent;
        }
        path.reverse();
        Arc::from(path)
    }
}

fn plane(normal: Vec3, point: Vec3, margin: f32) -> [f32; 4] {
    [normal.x, normal.y, normal.z, -normal.dot(point) - margin]
}

// `embed(transform).then(frame)` without a full 4x4 product for identity
// and pure 2D translation transforms, which dominate UI trees.
#[inline(never)]
#[expect(
    clippy::float_cmp,
    reason = "exact 2D translation check skips 4x4 matrix multiply"
)]
fn embed_then(transform: ProjectiveTransform, frame: &Mat4) -> Mat4 {
    let [[a, b, c], [d, e, f], [g, h, i]] = transform.matrix();
    if a == 1.0 && b == 0.0 && d == 0.0 && e == 1.0 && g == 0.0 && h == 0.0 && i == 1.0 {
        if c == 0.0 && f == 0.0 {
            return *frame;
        }
        let mut rows = frame.rows();
        for row in &mut rows {
            row[3] += row[0] * c + row[1] * f;
        }
        return Mat4::from_rows(rows);
    }
    embed(transform).then(frame)
}

/// A plane map of the frame's plane z = 0 as a 3D map: z stays and
/// distances along it scale as the plane's do not.
pub fn embed(transform: ProjectiveTransform) -> Mat4 {
    let [[a, b, c], [d, e, f], [g, h, i]] = transform.matrix();
    Mat4::from_rows([
        [a, b, 0.0, c],
        [d, e, 0.0, f],
        [0.0, 0.0, 1.0, 0.0],
        [g, h, 0.0, i],
    ])
}

/// The scene a layer shows, or `None`.
pub fn scene_of(layer: LayerRef<'_>) -> Option<&Scene3d> {
    // A walk asks each record it passes.
    if !layer.store().holds_space() {
        return None;
    }
    match layer.graphics_layer().space.as_deref()? {
        LayerSpace::Scene(scene) => Some(scene),
        LayerSpace::Surface(_) | LayerSpace::Transform(_) => None,
    }
}

/// Visits the space tree of each scene the window shows from `layer` down,
/// what its eye sees of it, and the map from the scene's own coordinates,
/// the top left of its layer's bounds at the origin, to the window, given
/// `to_window` for `layer`.
pub fn for_each_window_eye(
    layer: LayerRef<'_>,
    to_window: ProjectiveTransform,
    visit: &mut dyn FnMut(&SpaceTree<'_>, &EyeView<'_>, ProjectiveTransform),
) {
    for_each_window_scene(layer, to_window, &mut |scene_layer, to_window| {
        let Some(tree) = SpaceTree::of(scene_layer) else {
            return;
        };
        let rect = scene_layer.local_bounds();
        let view = EyeView::of(&tree, rect.size());
        visit(
            &tree,
            &view,
            ProjectiveTransform::translation(rect.x, rect.y).then(to_window),
        );
    });
}

impl EyeView<'_> {
    /// The map from the layer of seen surface `seen` to the window, as the
    /// eye shows it, given `to_window` for the scene's own coordinates;
    /// `None` for a surface whose mesh carries no texture plane.
    pub fn content_to_window(
        &self,
        seen: &SeenSurface<'_>,
        to_window: ProjectiveTransform,
    ) -> Option<ProjectiveTransform> {
        let content = seen.content;
        seen.surface
            .content_transform(&self.camera, self.size, content.size())
            .map(|shown| {
                ProjectiveTransform::translation(-content.x, -content.y)
                    .then(shown)
                    .then(to_window)
            })
    }
}

/// Visits each scene the window shows from `layer` down: a layer that
/// shows a scene outside every other scene's space, with the map from its
/// local space into the window, given `to_window` for `layer`.
pub fn for_each_window_scene<'a>(
    layer: LayerRef<'a>,
    to_window: ProjectiveTransform,
    visit: &mut dyn FnMut(LayerRef<'a>, ProjectiveTransform),
) {
    if scene_of(layer).is_some() {
        visit(layer, to_window);
        return;
    }
    for child in layer.children() {
        if child.has_space() {
            for_each_window_scene(child, child.transform_to_parent().then(to_window), visit);
        }
    }
}
