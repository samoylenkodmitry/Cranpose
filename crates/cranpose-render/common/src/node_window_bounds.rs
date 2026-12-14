// Where a scene draws each layout node in the window.

use std::sync::Arc;

use cranpose_core::NodeId;
use cranpose_ui_graphics::{
    Point, Rect, Size,
    space::{Camera, Mat4, Mesh, Vec3},
};

use crate::{graph::ProjectiveTransform, scene_store::LayerRef};

const WINDOW_BOUNDS_STEPS: u16 = 2;
pub(crate) const WINDOW_BOUNDS_POINTS: usize =
    (WINDOW_BOUNDS_STEPS as usize + 1) * (WINDOW_BOUNDS_STEPS as usize + 1);

// Keep cold 3x3 matrix helpers out of line so `-O2` LTO does not unroll nine
// homogeneous divides across the 3x3 UV grid or duplicate composition arms.
#[inline(never)]
fn map_point(transform: &ProjectiveTransform, point: Point) -> Point {
    transform.map_point(point)
}

#[inline(never)]
fn compose(first: ProjectiveTransform, second: ProjectiveTransform) -> ProjectiveTransform {
    first.then(second)
}

#[inline(never)]
fn bounds_for_rect(transform: &ProjectiveTransform, rect: Rect) -> Rect {
    transform.bounds_for_rect(rect)
}

#[cold]
#[inline(never)]
pub(crate) fn sample_surface_uvs(
    local: Rect,
    local_to_content: &ProjectiveTransform,
    content: Rect,
) -> [[f32; 2]; WINDOW_BOUNDS_POINTS] {
    let steps = f32::from(WINDOW_BOUNDS_STEPS);
    let inv_width = 1.0 / content.width.max(f32::MIN_POSITIVE);
    let inv_height = 1.0 / content.height.max(f32::MIN_POSITIVE);
    let mut uvs = [[0.0; 2]; WINDOW_BOUNDS_POINTS];
    let stride = WINDOW_BOUNDS_STEPS + 1;
    let total = stride * stride;
    for (index, slot) in (0..total).zip(&mut uvs) {
        let row = f32::from(index / stride);
        let column = f32::from(index % stride);
        let x = local.x + local.width * column / steps;
        let y = local.y + local.height * row / steps;
        let mapped = map_point(local_to_content, Point::new(x, y));
        *slot = [
            (mapped.x - content.x) * inv_width,
            (mapped.y - content.y) * inv_height,
        ];
    }
    uvs
}

#[cold]
#[inline(never)]
pub(crate) fn project_surface_bounds(
    camera: &Camera,
    viewport: Size,
    scene_to_window: ProjectiveTransform,
    transform: &Mat4,
    hits: &[Option<Vec3>],
) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    for hit in hits {
        let Some(hit) = *hit else {
            continue;
        };
        let world = transform.transform_point(hit);
        let Some(shown) = camera.project(world, viewport) else {
            continue;
        };
        let point = map_point(&scene_to_window, shown);
        let rect = Rect {
            x: point.x,
            y: point.y,
            width: 0.0,
            height: 0.0,
        };
        bounds = Some(match bounds {
            Some(current) => current.union(rect),
            None => rect,
        });
    }
    bounds
}

#[derive(Clone, Copy)]
enum SurfaceMap {
    Flat(ProjectiveTransform),
    Curved(usize),
}

#[derive(Clone, Copy)]
enum SurfaceFrame {
    Flat(ProjectiveTransform),
    Curved {
        index: usize,
        to_surface: ProjectiveTransform,
    },
}

struct CurvedSurface {
    mesh: Arc<Mesh>,
    transform: Mat4,
    content: Rect,
    camera: Camera,
    viewport: Size,
    scene_to_window: ProjectiveTransform,
    fallback: Option<ProjectiveTransform>,
    uvs: Vec<[f32; 2]>,
    nodes: Vec<(NodeId, Option<Rect>)>,
}

// A window carries zero or a handful of 3D mesh surfaces; scanning a flat list
// in reverse keeps last-entry-wins semantics without instantiating a hash table.
fn find_surface(surfaces: &[(NodeId, SurfaceMap)], node_id: NodeId) -> Option<SurfaceMap> {
    surfaces
        .iter()
        .rev()
        .find_map(|&(id, map)| (id == node_id).then_some(map))
}

#[cold]
#[inline(never)]
fn record_curved_node(
    surface: &mut CurvedSurface,
    node_id: NodeId,
    rect: Rect,
    to_surface: ProjectiveTransform,
) {
    let uvs = sample_surface_uvs(rect, &to_surface, surface.content);
    surface.uvs.extend_from_slice(&uvs);
    let fallback = surface.fallback.map(|to_window| {
        let combined = compose(to_surface, to_window);
        bounds_for_rect(&combined, rect)
    });
    surface.nodes.push((node_id, fallback));
}

#[cold]
#[inline(never)]
fn project_curved_surfaces(curved: &[CurvedSurface], visit: &mut dyn FnMut(NodeId, Rect)) {
    let mut hits = Vec::new();
    for surface in curved {
        if surface.uvs.is_empty() {
            continue;
        }
        hits.resize(surface.uvs.len(), None);
        surface.mesh.points_at(&surface.uvs, &mut hits);
        for (&(node_id, fallback), chunk) in surface
            .nodes
            .iter()
            .zip(hits.as_chunks::<WINDOW_BOUNDS_POINTS>().0)
        {
            if let Some(rect) = project_surface_bounds(
                &surface.camera,
                surface.viewport,
                surface.scene_to_window,
                &surface.transform,
                chunk,
            )
            .or(fallback)
            {
                visit(node_id, rect);
            }
        }
    }
}

// Visits each layout node that `root` draws with its bounds in the window.
// Flat mesh surfaces use their exact projective transform; curved or warped
// surfaces batch a 3x3 UV grid per node into one triangle scan per surface
// instead of extrapolating the mesh's center tangent plane.
#[cold]
#[inline(never)]
pub(crate) fn visit_scene_node_window_bounds(
    root: LayerRef<'_>,
    visit: &mut dyn FnMut(NodeId, Rect),
) {
    let mut surfaces = Vec::new();
    let mut curved = Vec::new();
    let identity = ProjectiveTransform::identity();
    crate::space::for_each_window_eye(root, identity, &mut |_, view, scene_to_window| {
        for seen in view.surfaces.iter().filter(|seen| seen.mesh == 0) {
            let Some(node_id) = seen.layer.node_id() else {
                continue;
            };
            let fallback = view.content_to_window(seen, scene_to_window);
            if seen.surface.mesh.has_flat_texture_plane() {
                if let Some(to_window) = fallback {
                    surfaces.push((node_id, SurfaceMap::Flat(to_window)));
                }
                continue;
            }
            let index = curved.len();
            curved.push(CurvedSurface {
                mesh: Arc::clone(&seen.surface.mesh),
                transform: seen.surface.transform,
                content: seen.content,
                camera: view.camera,
                viewport: view.size,
                scene_to_window,
                fallback,
                uvs: Vec::new(),
                nodes: Vec::new(),
            });
            surfaces.push((node_id, SurfaceMap::Curved(index)));
        }
    });

    collect_bounds(
        root,
        SurfaceFrame::Flat(identity),
        &surfaces,
        &mut curved,
        visit,
    );
    if !curved.is_empty() {
        project_curved_surfaces(&curved, visit);
    }
}

#[inline(never)]
fn collect_bounds(
    layer: LayerRef<'_>,
    parent: SurfaceFrame,
    surfaces: &[(NodeId, SurfaceMap)],
    curved: &mut [CurvedSurface],
    visit: &mut dyn FnMut(NodeId, Rect),
) {
    let node_id = layer.node_id();
    let frame = match node_id.and_then(|id| find_surface(surfaces, id)) {
        Some(SurfaceMap::Flat(to_window)) => SurfaceFrame::Flat(to_window),
        Some(SurfaceMap::Curved(index)) => SurfaceFrame::Curved {
            index,
            to_surface: ProjectiveTransform::identity(),
        },
        None => {
            let step = layer.transform_to_parent();
            match parent {
                SurfaceFrame::Flat(to_window) => SurfaceFrame::Flat(compose(step, to_window)),
                SurfaceFrame::Curved { index, to_surface } => SurfaceFrame::Curved {
                    index,
                    to_surface: compose(step, to_surface),
                },
            }
        }
    };
    if let Some(node_id) = node_id {
        visit_node_bounds(node_id, layer.node_rect(), frame, curved, visit);
    }
    for child in layer.children() {
        collect_bounds(child, frame, surfaces, curved, visit);
    }
    let content_offset = layer.content_offset();
    for &leaf in layer.owned_leaves() {
        let rect = leaf
            .bounds_in_parent()
            .translate(content_offset.x, content_offset.y);
        visit_node_bounds(leaf.node_id(), rect, frame, curved, visit);
    }
}

fn visit_node_bounds(
    node_id: NodeId,
    rect: Rect,
    frame: SurfaceFrame,
    curved: &mut [CurvedSurface],
    visit: &mut dyn FnMut(NodeId, Rect),
) {
    match frame {
        SurfaceFrame::Flat(to_window) => visit(node_id, bounds_for_rect(&to_window, rect)),
        SurfaceFrame::Curved { index, to_surface } => {
            record_curved_node(&mut curved[index], node_id, rect, to_surface);
        }
    }
}
