// Where a scene draws each layout node in the window.

use std::sync::Arc;

use cranpose_core::{NodeId, collections::map::HashMap};
use cranpose_ui_graphics::{
    Point, Rect, Size,
    space::{Camera, Mat4, Mesh, Vec3},
};

use crate::{graph::ProjectiveTransform, scene_store::LayerRef};

const WINDOW_BOUNDS_STEPS: u16 = 2;
pub(crate) const WINDOW_BOUNDS_POINTS: usize =
    (WINDOW_BOUNDS_STEPS as usize + 1) * (WINDOW_BOUNDS_STEPS as usize + 1);

pub(crate) fn sample_surface_uvs(
    local: Rect,
    local_to_content: &ProjectiveTransform,
    content: Rect,
) -> [[f32; 2]; WINDOW_BOUNDS_POINTS] {
    let steps = f32::from(WINDOW_BOUNDS_STEPS);
    let inv_width = 1.0 / content.width.max(f32::MIN_POSITIVE);
    let inv_height = 1.0 / content.height.max(f32::MIN_POSITIVE);
    let mut uvs = [[0.0; 2]; WINDOW_BOUNDS_POINTS];
    let stride = WINDOW_BOUNDS_STEPS as usize + 1;
    for row in 0..=WINDOW_BOUNDS_STEPS {
        let y = local.y + local.height * f32::from(row) / steps;
        for column in 0..=WINDOW_BOUNDS_STEPS {
            let x = local.x + local.width * f32::from(column) / steps;
            let mapped = local_to_content.map_point(Point::new(x, y));
            uvs[row as usize * stride + column as usize] = [
                (mapped.x - content.x) * inv_width,
                (mapped.y - content.y) * inv_height,
            ];
        }
    }
    uvs
}

pub(crate) fn project_surface_bounds(
    camera: &Camera,
    viewport: Size,
    scene_to_window: ProjectiveTransform,
    transform: &Mat4,
    hits: &[Option<Vec3>],
) -> Option<Rect> {
    hits.iter()
        .filter_map(|hit| {
            let world = transform.transform_point((*hit)?);
            let shown = camera.project(world, viewport)?;
            let point = scene_to_window.map_point(shown);
            Some(Rect {
                x: point.x,
                y: point.y,
                width: 0.0,
                height: 0.0,
            })
        })
        .reduce(|bounds, point| bounds.union(point))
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

// Visits each layout node that `root` draws with its bounds in the window.
// Flat mesh surfaces use their exact projective transform; curved or warped
// surfaces batch a 3x3 UV grid per node into one triangle scan per surface
// instead of extrapolating the mesh's center tangent plane.
pub(crate) fn visit_scene_node_window_bounds(
    root: LayerRef<'_>,
    visit: &mut dyn FnMut(NodeId, Rect),
) {
    let mut surfaces = HashMap::default();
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
                    surfaces.insert(node_id, SurfaceMap::Flat(to_window));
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
            surfaces.insert(node_id, SurfaceMap::Curved(index));
        }
    });

    collect_bounds(
        root,
        SurfaceFrame::Flat(identity),
        &surfaces,
        &mut curved,
        visit,
    );

    let mut hits = Vec::new();
    for surface in &curved {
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

fn collect_bounds(
    layer: LayerRef<'_>,
    parent: SurfaceFrame,
    surfaces: &HashMap<NodeId, SurfaceMap>,
    curved: &mut [CurvedSurface],
    visit: &mut dyn FnMut(NodeId, Rect),
) {
    let frame = match layer.node_id().and_then(|node_id| surfaces.get(&node_id)) {
        Some(SurfaceMap::Flat(to_window)) => SurfaceFrame::Flat(*to_window),
        Some(SurfaceMap::Curved(index)) => SurfaceFrame::Curved {
            index: *index,
            to_surface: ProjectiveTransform::identity(),
        },
        None => match parent {
            SurfaceFrame::Flat(to_window) => {
                SurfaceFrame::Flat(layer.transform_to_parent().then(to_window))
            }
            SurfaceFrame::Curved { index, to_surface } => SurfaceFrame::Curved {
                index,
                to_surface: layer.transform_to_parent().then(to_surface),
            },
        },
    };
    if let Some(node_id) = layer.node_id() {
        let rect = layer.node_rect();
        match frame {
            SurfaceFrame::Flat(to_window) => visit(node_id, to_window.bounds_for_rect(rect)),
            SurfaceFrame::Curved { index, to_surface } => {
                let surface = &mut curved[index];
                let uvs = sample_surface_uvs(rect, &to_surface, surface.content);
                surface.uvs.extend_from_slice(&uvs);
                let fallback = surface
                    .fallback
                    .map(|to_window| to_surface.then(to_window).bounds_for_rect(rect));
                surface.nodes.push((node_id, fallback));
            }
        }
    }
    for child in layer.children() {
        collect_bounds(child, frame, surfaces, curved, visit);
    }
}
