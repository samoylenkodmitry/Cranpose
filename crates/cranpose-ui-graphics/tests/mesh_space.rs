use std::sync::Arc;

use cranpose_ui_graphics::{
    Point, Size,
    space::{
        Camera, Light, Mat4, Material, Mesh, MeshError, MeshSurface, ObjErrorKind, TextureEdges,
        Vec3,
    },
};

const VIEWPORT: Size = Size {
    width: 800.0,
    height: 600.0,
};
const CONTENT: Size = Size {
    width: 400.0,
    height: 300.0,
};

fn close(a: Point, b: Point) -> bool {
    (a.x - b.x).abs() < 0.05 && (a.y - b.y).abs() < 0.05
}

fn camera() -> Camera {
    Camera::look_at(
        Vec3::new(120.0, -80.0, -900.0),
        Vec3::new(0.0, 0.0, 200.0),
        Vec3::new(0.0, 1.0, 0.0),
        700.0,
    )
}

/// A plane surface of `CONTENT`'s size, turned and moved into the scene.
fn wall() -> MeshSurface {
    MeshSurface {
        mesh: Arc::new(Mesh::plane()),
        transform: Mat4::scaling(Vec3::new(CONTENT.width, CONTENT.height, 1.0))
            .then(&Mat4::rotation_y(0.6))
            .then(&Mat4::translation(Vec3::new(-150.0, -100.0, 300.0))),
        material: Material::Unlit,
        casts_shadow: false,
        solid: true,
    }
}

#[test]
fn a_flat_surface_maps_its_content_where_the_camera_sees_it() {
    let camera = camera();
    let wall = wall();
    let transform = wall
        .content_transform(&camera, VIEWPORT, CONTENT)
        .expect("a plane has a texture plane");
    for content in [
        Point::new(0.0, 0.0),
        Point::new(400.0, 0.0),
        Point::new(0.0, 300.0),
        Point::new(250.0, 120.0),
    ] {
        let scene = wall
            .point_at(content, CONTENT)
            .expect("the plane covers its content");
        let seen = camera
            .project(scene, VIEWPORT)
            .expect("in front of the eye");
        let mapped = transform.map_point(content);
        assert!(
            close(mapped, seen),
            "content point {content:?} maps to {mapped:?}, but the camera sees it at {seen:?}"
        );
    }
}

#[test]
fn a_camera_one_focal_length_from_a_facing_plane_shows_it_at_its_own_size() {
    let focal_length = 700.0;
    let camera = Camera::look_at(
        Vec3::new(VIEWPORT.width * 0.5, VIEWPORT.height * 0.5, -focal_length),
        Vec3::new(VIEWPORT.width * 0.5, VIEWPORT.height * 0.5, 0.0),
        Vec3::new(0.0, 1.0, 0.0),
        focal_length,
    );
    let screen = MeshSurface {
        mesh: Arc::new(Mesh::plane()),
        transform: Mat4::scaling(Vec3::new(VIEWPORT.width, VIEWPORT.height, 1.0)),
        material: Material::Unlit,
        casts_shadow: false,
        solid: true,
    };
    let transform = screen
        .content_transform(&camera, VIEWPORT, VIEWPORT)
        .expect("a plane has a texture plane");
    for point in [
        Point::new(0.0, 0.0),
        Point::new(800.0, 600.0),
        Point::new(321.0, 77.0),
    ] {
        assert!(
            close(transform.map_point(point), point),
            "{point:?} moved to {:?}",
            transform.map_point(point)
        );
    }
}

#[test]
fn the_ray_through_a_shown_point_meets_the_content_point_shown_there() {
    let camera = camera();
    let wall = wall();
    let content = Point::new(310.0, 45.0);
    let shown = camera
        .project(
            wall.point_at(content, CONTENT).expect("on the plane"),
            VIEWPORT,
        )
        .expect("in front of the eye");
    let ray = camera.ray(shown, VIEWPORT).expect("the view inverts");
    let hit = wall.cast(ray, CONTENT).expect("the ray meets the wall");
    assert!(
        close(hit.point, content),
        "met {:?} instead of {content:?}",
        hit.point
    );
}

#[test]
fn a_ray_meets_the_nearer_of_two_surfaces_first() {
    let camera = camera();
    let far = wall();
    let near = MeshSurface {
        transform: far
            .transform
            .then(&Mat4::translation(Vec3::new(0.0, 0.0, -200.0))),
        ..far.clone()
    };
    let shown = camera
        .project(
            far.point_at(Point::new(200.0, 150.0), CONTENT)
                .expect("on the plane"),
            VIEWPORT,
        )
        .expect("in front of the eye");
    let ray = camera.ray(shown, VIEWPORT).expect("the view inverts");
    let (near_hit, far_hit) = (near.cast(ray, CONTENT), far.cast(ray, CONTENT));
    let (Some(near_hit), Some(far_hit)) = (near_hit, far_hit) else {
        panic!("the ray meets both walls: {near_hit:?} {far_hit:?}");
    };
    assert!(near_hit.distance < far_hit.distance);
}

#[test]
fn a_drag_past_a_flat_surface_goes_on_along_its_plane() {
    let camera = camera();
    let wall = wall();
    let past_the_edge = Point::new(CONTENT.width + 60.0, 100.0);
    let scene = wall.transform.transform_point(Vec3::new(
        past_the_edge.x / CONTENT.width,
        past_the_edge.y / CONTENT.height,
        0.0,
    ));
    let shown = camera
        .project(scene, VIEWPORT)
        .expect("in front of the eye");
    let ray = camera.ray(shown, VIEWPORT).expect("the view inverts");
    assert!(wall.cast(ray, CONTENT).is_none(), "the ray misses the wall");
    let held = wall
        .cast(
            camera
                .ray(
                    camera
                        .project(
                            wall.point_at(Point::new(390.0, 100.0), CONTENT)
                                .expect("on the plane"),
                            VIEWPORT,
                        )
                        .expect("in front of the eye"),
                    VIEWPORT,
                )
                .expect("the view inverts"),
            CONTENT,
        )
        .expect("the drag starts on the wall");
    let dragged = wall
        .cast_plane(ray, held.triangle, CONTENT)
        .expect("the ray meets the wall's plane");
    assert!(close(dragged, past_the_edge), "dragged to {dragged:?}");
}

#[test]
fn nothing_shows_behind_the_eye() {
    let camera = camera();
    let behind = camera.eye() - Vec3::new(0.0, 0.0, 50.0);
    assert!(camera.project(behind, VIEWPORT).is_none());
}

#[test]
fn a_sphere_faces_the_viewer_with_its_texture_middle() {
    let sphere = Mesh::sphere(32, 16);
    let plane = sphere
        .texture_plane()
        .expect("the sphere's middle lies on it");
    let middle = plane.at([0.5, 0.5]);
    assert!((middle - Vec3::new(0.0, 0.0, -1.0)).length() < 1e-3);
    assert!(
        plane.u_axis.x > 0.0 && plane.v_axis.y > 0.0,
        "the texture reads left to right and top to bottom on the sphere's front"
    );
}

#[test]
fn an_obj_quad_makes_two_triangles_with_its_texture_counted_from_the_top() {
    let mesh = Mesh::from_obj(
        "# a square\n\
         v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\n\
         vt 0 1\nvt 1 1\nvt 1 0\nvt 0 0\n\
         usemtl ignored\n\
         f 1/1 2/2 3/3 4/4\n",
    )
    .expect("a valid file");
    assert_eq!(mesh.indices().len(), 6);
    assert_eq!(mesh.uvs()[0], [0.0, 0.0], "OBJ's v counts from the bottom");
    assert_eq!(mesh.uvs()[2], [1.0, 1.0]);
}

#[test]
fn negative_obj_indices_count_back_from_the_last_vertex() {
    let mesh = Mesh::from_obj("v 0 0 0\nv 1 0 0\nv 0 1 0\nf -3 -2 -1\n").expect("a valid file");
    assert_eq!(
        mesh.positions(),
        &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]]
    );
    assert_eq!(
        mesh.uvs(),
        &[[0.0, 0.0]; 3],
        "a face without texture coordinates"
    );
    let normal = Vec3::from_array(mesh.normals()[0]);
    assert!(
        (normal.length() - 1.0).abs() < 1e-5,
        "smooth normals are made"
    );
}

#[test]
fn an_obj_face_that_names_a_missing_vertex_reports_its_line() {
    let error = Mesh::from_obj("v 0 0 0\nv 1 0 0\n\nf 1 2 3\n").expect_err("vertex 3 is missing");
    assert_eq!(error.line, 4);
    assert_eq!(error.kind, ObjErrorKind::IndexOutOfRange);
}

#[test]
fn a_mesh_whose_parts_disagree_is_refused() {
    let positions = vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
    assert_eq!(
        Mesh::new(positions.clone(), vec![[0.0, 0.0]; 2], None, vec![0, 1, 2]).err(),
        Some(MeshError::AttributeCountMismatch)
    );
    assert_eq!(
        Mesh::new(positions, vec![[0.0, 0.0]; 3], None, vec![0, 1, 3]).err(),
        Some(MeshError::IndexOutOfRange)
    );
}

const SDF_RADIUS: f32 = 0.8;

fn sdf_sphere() -> Mesh {
    Mesh::from_sdf(
        |point| point.length() - SDF_RADIUS,
        (Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)),
        24,
    )
    .expect("the sphere's surface lies in the box")
}

#[test]
fn a_signed_distance_field_gives_its_surface_with_outward_normals() {
    let mesh = sdf_sphere();
    let cell = 2.0 / 24.0;
    for (position, normal) in mesh.positions().iter().zip(mesh.normals()) {
        let position = Vec3::from_array(*position);
        assert!(
            (position.length() - SDF_RADIUS).abs() < cell * 0.5,
            "{position:?} lies on the sphere within half a cell"
        );
        assert!(
            Vec3::from_array(*normal).dot(position) > 0.0,
            "the normal at {position:?} points out of the sphere"
        );
    }
    // A ray from the viewer's side meets the surface where the sphere is.
    let hit = mesh
        .cast(Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 1.0))
        .expect("the ray meets the surface");
    assert!((hit.distance - (5.0 - SDF_RADIUS)).abs() < cell);
    assert!(
        (hit.uv[0] - 0.5).abs() < 0.05 && (hit.uv[1] - 0.5).abs() < 0.05,
        "the texture's middle faces the viewer: {:?}",
        hit.uv
    );
}

#[test]
fn a_signed_distance_field_gives_a_closed_surface_on_a_grid_of_any_fineness() {
    for resolution in [2, 62, 63, 64, 65, 127, 128] {
        let mesh = Mesh::from_sdf(
            |point| point.length() - SDF_RADIUS,
            (Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)),
            resolution,
        )
        .expect("the sphere's surface lies in the box");
        // The seam's vertices have copies, so a place names a corner.
        let place = |index: u32| mesh.positions()[index as usize].map(f32::to_bits);
        let mut open = std::collections::BTreeSet::new();
        for triangle in mesh.indices().as_chunks::<3>().0 {
            for (from, to) in [(0, 1), (1, 2), (2, 0)] {
                let (from, to) = (place(triangle[from]), place(triangle[to]));
                if !open.remove(&(to, from)) {
                    open.insert((from, to));
                }
            }
        }
        assert!(
            open.is_empty(),
            "{} sides have one triangle at resolution {resolution}",
            open.len()
        );
    }
}

#[test]
fn a_field_without_a_surface_in_its_box_gives_no_mesh() {
    let empty = Mesh::from_sdf(
        |point| point.length() + 1.0,
        (Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)),
        8,
    );
    assert_eq!(empty.err(), Some(MeshError::Empty));
}

#[test]
fn a_surface_content_space_lies_on_its_mesh_with_depth_into_it() {
    let wall = wall();
    let to_scene = wall
        .content_to_scene(CONTENT)
        .expect("a plane has a content space");
    let content = Point::new(130.0, 70.0);
    let on_mesh = wall.point_at(content, CONTENT).expect("on the wall");
    let mapped = to_scene.transform_point(Vec3::new(content.x, content.y, 0.0));
    assert!(
        (mapped - on_mesh).length() < 1e-3,
        "content point {content:?} maps to {mapped:?}, not {on_mesh:?}"
    );
    // The wall is a content pixel to a scene pixel, so 50 units of depth go
    // 50 scene pixels into it, away from the side the camera sees it from.
    let deeper = to_scene.transform_point(Vec3::new(content.x, content.y, 50.0));
    assert!(((deeper - mapped).length() - 50.0).abs() < 1e-3);
    let eye = camera().eye();
    assert!(
        (deeper - eye).length() > (mapped - eye).length(),
        "depth goes into the wall, away from the eye"
    );
    let raised = wall.placed_by(&to_scene);
    assert_eq!(
        raised.transform,
        wall.transform.then(&to_scene),
        "a surface placed by the space takes its transform after its own"
    );
}

#[test]
fn mesh_cast_handles_flat_planes_bounds_rejects_and_interior_origins() {
    let plane = Mesh::plane();
    let hit = plane
        .cast(Vec3::new(0.25, 0.75, -2.0), Vec3::new(0.0, 0.0, 1.0))
        .expect("perpendicular ray hits flat plane");
    assert!((hit.distance - 2.0).abs() < 1e-4);
    assert!((hit.uv[0] - 0.25).abs() < 1e-4 && (hit.uv[1] - 0.75).abs() < 1e-4);

    assert!(
        plane
            .cast(Vec3::new(0.5, 0.5, 2.0), Vec3::new(0.0, 0.0, 1.0))
            .is_none(),
        "plane behind origin must miss"
    );
    assert!(
        plane
            .cast(Vec3::new(2.0, 0.5, -2.0), Vec3::new(0.0, 0.0, 1.0))
            .is_none(),
        "ray outside plane bounds must miss"
    );
    assert!(
        plane
            .cast(Vec3::new(0.5, 0.5, 0.0), Vec3::new(1.0, 0.0, 0.0))
            .is_none(),
        "ray parallel to plane must miss"
    );

    let sphere = Mesh::sphere(12, 12);
    let inside = sphere
        .cast(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0))
        .expect("ray from inside sphere hits shell");
    assert!((inside.distance - 1.0).abs() < 0.05);
    assert!(
        sphere
            .cast(Vec3::new(3.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 1.0))
            .is_none(),
        "ray missing sphere bounds must return None"
    );

    let center = plane.point_at([0.5, 0.5]).expect("center on plane");
    assert!((center - Vec3::new(0.5, 0.5, 0.0)).length() < 1e-4);
    assert!(plane.point_at([1.2, 0.5]).is_none());
}

fn curved_grid_mesh(cols: u16, rows: u16, wave_amp: f32) -> Mesh {
    let count = usize::from(cols) * usize::from(rows);
    let mut positions = Vec::with_capacity(count);
    let mut uvs = Vec::with_capacity(count);
    let max_r = f32::from(rows - 1);
    let max_c = f32::from(cols - 1);
    for r in 0..rows {
        let v = f32::from(r) / max_r;
        for c in 0..cols {
            let u = f32::from(c) / max_c;
            let z = wave_amp * (u * std::f32::consts::PI).sin() * (v * std::f32::consts::PI).sin();
            positions.push([u * 100.0, v * 80.0, z]);
            uvs.push([u, v]);
        }
    }
    let mut indices = Vec::with_capacity(usize::from(cols - 1) * usize::from(rows - 1) * 6);
    for r in 0..rows - 1 {
        for c in 0..cols - 1 {
            let tl = u32::from(r) * u32::from(cols) + u32::from(c);
            let bl = u32::from(r + 1) * u32::from(cols) + u32::from(c);
            indices.extend([tl, tl + 1, bl, bl, tl + 1, bl + 1]);
        }
    }
    Mesh::new(positions, uvs, None, indices)
        .expect("grid mesh")
        .with_texture_edges(TextureEdges::Outline)
}

#[test]
fn mesh_with_vertices_shares_indices_and_recomputes_bounds_and_plane() {
    let base = curved_grid_mesh(12, 10, 12.0);
    assert_eq!(
        base.with_vertices(vec![[0.0, 0.0, 0.0]], None).err(),
        Some(MeshError::AttributeCountMismatch)
    );
    assert_eq!(
        base.with_vertices(base.positions().to_vec(), Some(vec![[0.0, 0.0, 1.0]]))
            .err(),
        Some(MeshError::AttributeCountMismatch)
    );

    let shifted: Vec<[f32; 3]> = base
        .positions()
        .iter()
        .map(|&[x, y, z]| [x + 15.0, y - 5.0, z * 2.0 - 4.0])
        .collect();
    let derived = base
        .with_vertices(shifted.clone(), None)
        .expect("matching vertex count succeeds");
    let fresh = Mesh::new(shifted, base.uvs().to_vec(), None, base.indices().to_vec())
        .expect("fresh mesh")
        .with_texture_edges(TextureEdges::Outline);

    assert_ne!(base.id(), derived.id());
    assert_eq!(base.indices_id(), derived.indices_id());
    assert_ne!(base.indices_id(), fresh.indices_id());
    assert_eq!(derived.texture_edges(), TextureEdges::Outline);
    assert_eq!(derived.uvs(), base.uvs());
    assert_eq!(derived.indices(), base.indices());
    assert_eq!(derived.bounds(), fresh.bounds());
    assert_eq!(derived.texture_plane(), fresh.texture_plane());
    assert_eq!(derived.point_at([0.5, 0.5]), fresh.point_at([0.5, 0.5]));
}

fn assert_encloses(lo: Vec3, hi: Vec3, point: Vec3) {
    assert!(
        lo.x <= point.x
            && point.x <= hi.x
            && lo.y <= point.y
            && point.y <= hi.y
            && lo.z <= point.z
            && point.z <= hi.z,
        "bounds ({lo:?}..={hi:?}) excluded transformed point {point:?}"
    );
}

#[test]
fn bounds_in_and_mat4_inverse_match_corners_and_shadow_projection() {
    let affine = Mat4::scaling(Vec3::new(2.0, 3.0, 0.5))
        .then(&Mat4::rotation_x(0.4))
        .then(&Mat4::rotation_y(-0.7))
        .then(&Mat4::translation(Vec3::new(12.0, -34.0, 56.0)));
    let assert_near_identity = |mat: Mat4| {
        for (r, row) in mat.rows().iter().enumerate() {
            for (c, &value) in row.iter().enumerate() {
                let expected = if r == c { 1.0 } else { 0.0 };
                assert!(
                    (value - expected).abs() < 1e-4,
                    "row {r} col {c}: {value} != {expected}"
                );
            }
        }
    };
    let inv = affine.inverse().expect("affine matrix inverts");
    assert_near_identity(affine.then(&inv));
    let projective = Mat4::from_rows([
        [1.5, 0.1, 0.0, 4.0],
        [-0.2, 2.0, 0.3, -2.0],
        [0.0, 0.1, 1.2, 3.0],
        [0.01, -0.02, 0.03, 1.0],
    ]);
    let proj_inv = projective.inverse().expect("projective matrix inverts");
    assert_near_identity(projective.then(&proj_inv));
    let singular = Mat4::scaling(Vec3::new(1.0, 0.0, 1.0));
    assert!(singular.inverse().is_none());

    let mesh = curved_grid_mesh(8, 8, 10.0);
    let (mlo, mhi) = mesh.bounds();
    for mat in [affine, projective] {
        let (lo, hi) = mesh.bounds_in(&mat);
        let mut ref_lo = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut ref_hi = -ref_lo;
        for corner in 0..8 {
            let p = mat.transform_point(Vec3::new(
                if corner & 1 == 0 { mlo.x } else { mhi.x },
                if corner & 2 == 0 { mlo.y } else { mhi.y },
                if corner & 4 == 0 { mlo.z } else { mhi.z },
            ));
            ref_lo = ref_lo.min(p);
            ref_hi = ref_hi.max(p);
        }
        assert!((lo - ref_lo).length() < 1e-3, "{lo:?} != {ref_lo:?}");
        assert!((hi - ref_hi).length() < 1e-3, "{hi:?} != {ref_hi:?}");
    }

    let surface = MeshSurface {
        mesh: Arc::new(mesh),
        transform: Mat4::translation(Vec3::new(-50.0, -40.0, 150.0)),
        material: Material::Lit,
        casts_shadow: true,
        solid: true,
    };
    let light = Light {
        direction: Vec3::new(0.2, 0.4, 0.9),
        ambient: 0.3,
        shadows: true,
        size: 0.02,
    };
    let proj = light
        .shadow_projection([&surface], [&surface], (&camera(), VIEWPORT))
        .expect("visible receiver casts a shadow projection");
    let mid = surface
        .transform
        .transform_point(surface.mesh.point_at([0.5, 0.5]).expect("grid middle"));
    let clip = proj.transform_point(mid);
    assert!((-1.0..=1.0).contains(&clip.x));
    assert!((-1.0..=1.0).contains(&clip.y));
    assert!((0.0..=1.0).contains(&clip.z));
}

#[test]
fn bounds_in_encloses_every_vertex_and_preserves_tiny_w() {
    let affine = Mat4::scaling(Vec3::new(2.0, 3.0, 0.5))
        .then(&Mat4::rotation_x(0.4))
        .then(&Mat4::rotation_y(-0.7))
        .then(&Mat4::translation(Vec3::new(12.0, -34.0, 56.0)));
    let projective = Mat4::from_rows([
        [1.5, 0.1, 0.0, 4.0],
        [-0.2, 2.0, 0.3, -2.0],
        [0.0, 0.1, 1.2, 3.0],
        [0.001, -0.002, 0.003, 1.0],
    ]);
    let mesh = curved_grid_mesh(8, 8, 10.0);
    let tiny = Mesh::new(
        vec![[0.1, 0.1, 0.1], [1.3, 0.1, 0.2], [0.1, 1.7, 0.3]],
        vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        None,
        vec![0, 1, 2],
    )
    .expect("valid triangle mesh");
    for (subject, mats) in [
        (&mesh, [Mat4::IDENTITY, affine, projective]),
        (
            &tiny,
            [
                affine,
                projective,
                Mat4::from_rows([
                    [1.5, 0.1, 0.0, 4.0],
                    [-0.2, 2.0, 0.3, -2.0],
                    [0.0, 0.1, 1.2, 3.0],
                    [0.01, -0.02, 0.03, 1.0],
                ]),
            ],
        ),
    ] {
        let (mlo, mhi) = subject.bounds();
        for mat in mats {
            let (lo, hi) = subject.bounds_in(&mat);
            let mut ref_lo = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
            let mut ref_hi = -ref_lo;
            for &pos in subject.positions() {
                assert_encloses(lo, hi, mat.transform_point(Vec3::from_array(pos)));
            }
            for corner in 0..8 {
                let corner_point = Vec3::new(
                    if corner & 1 == 0 { mlo.x } else { mhi.x },
                    if corner & 2 == 0 { mlo.y } else { mhi.y },
                    if corner & 4 == 0 { mlo.z } else { mhi.z },
                );
                let transformed = mat.transform_point(corner_point);
                assert_encloses(lo, hi, transformed);
                ref_lo = ref_lo.min(transformed);
                ref_hi = ref_hi.max(transformed);
            }
            assert!((lo - ref_lo).length() < 1e-3, "{lo:?} != {ref_lo:?}");
            assert!((hi - ref_hi).length() < 1e-3, "{hi:?} != {ref_hi:?}");
        }
    }

    // Direct division preserves x / w == 1.0 even when 1.0 / w would overflow f32.
    let subnormal = Mat4::from_rows([
        [1.0e-40, 0.0, 0.0, 0.0],
        [0.0, 1.0e-40, 0.0, 0.0],
        [0.0, 0.0, 1.0e-40, 0.0],
        [0.0, 0.0, 0.0, 1.0e-40],
    ]);
    assert_eq!(
        subnormal.transform_point(Vec3::new(1.0, 1.0, 1.0)),
        Vec3::new(1.0, 1.0, 1.0)
    );

    let (reclaimed_pos, reclaimed_norm) = tiny.into_vertices();
    assert_eq!(reclaimed_pos.len(), 3);
    assert_eq!(reclaimed_norm.len(), 3);
}

#[test]
fn with_vertices_texture_plane_matches_fresh_mesh_bit_for_bit() {
    let base = curved_grid_mesh(16, 12, 0.0);
    // Warm the topology's UV probes on the flat template, then deform it.
    let flat_plane = base.texture_plane().expect("flat grid has a texture plane");
    assert_eq!(flat_plane.origin, Vec3::new(0.0, 0.0, 0.0));
    assert_eq!(flat_plane.u_axis, Vec3::new(100.0, 0.0, 0.0));
    assert_eq!(flat_plane.v_axis, Vec3::new(0.0, 80.0, 0.0));

    let deformed_positions: Vec<[f32; 3]> = base
        .positions()
        .iter()
        .zip(base.uvs())
        .map(|(&[x, y, _], &[u, v])| {
            let ripple = ((u - 0.3) * (u - 0.3) * 2.5 + (v - 0.4) * (v - 0.4) * 1.75) * 24.0
                + (v - 0.5) * 14.0;
            [x + v * 12.0, y + u * 8.0, ripple]
        })
        .collect();

    let derived = base
        .with_vertices(deformed_positions.clone(), None)
        .expect("deformed grid matches vertex count");
    let fresh = Mesh::new(
        deformed_positions,
        base.uvs().to_vec(),
        None,
        base.indices().to_vec(),
    )
    .expect("fresh deformed mesh");

    let derived_plane = derived
        .texture_plane()
        .expect("derived curved grid has a texture plane");
    let fresh_plane = fresh
        .texture_plane()
        .expect("fresh curved grid has a texture plane");
    // Exact plane bits recorded from commit 8553d19a2 before #2727 cached UV probes.
    assert_eq!(
        derived_plane.origin,
        Vec3::new(
            f32::from_bits(0x3900_0000),
            f32::from_bits(0x0000_0000),
            f32::from_bits(0xc1a1_d008),
        )
    );
    assert_eq!(
        derived_plane.u_axis,
        Vec3::new(
            f32::from_bits(0x42c7_ffe0),
            f32::from_bits(0x4100_0000),
            f32::from_bits(0x41c0_0008),
        )
    );
    assert_eq!(
        derived_plane.v_axis,
        Vec3::new(
            f32::from_bits(0x4140_0000),
            f32::from_bits(0x42a0_0000),
            f32::from_bits(0x41b3_3340),
        )
    );
    assert_eq!(derived_plane, fresh_plane);
    assert_eq!(derived.indices_id(), base.indices_id());
}

// The mesh again with each texture coordinate moved by `place`.
fn with_uvs(mesh: &Mesh, place: impl Fn([f32; 2]) -> [f32; 2]) -> Mesh {
    let uvs = mesh.uvs().iter().copied().map(place).collect();
    Mesh::new(
        mesh.positions().to_vec(),
        uvs,
        None,
        mesh.indices().to_vec(),
    )
    .expect("the mesh keeps its shape")
}

#[test]
fn a_search_for_many_texture_places_finds_what_a_search_for_each_finds() {
    let sheet = || curved_grid_mesh(21, 15, 30.0);
    let shapes: [(&str, &dyn Fn() -> Mesh); 5] = [
        ("a sheet", &sheet),
        ("a sphere with seams", &|| Mesh::sphere(24, 12)),
        ("a texture past its edges", &|| {
            with_uvs(&sheet(), |[u, v]| [u * 2.5 - 0.7, v * 1.6 - 0.3])
        }),
        ("a folded texture, whose first triangle shows", &|| {
            with_uvs(&sheet(), |[u, v]| [(2.0 * u - 1.0).abs(), v])
        }),
        ("faces that each show the whole texture", &|| {
            with_uvs(&sheet(), |[u, v]| {
                [(u * 20.0).round() % 2.0, (v * 14.0).round() % 2.0]
            })
        }),
    ];
    let places: Vec<[f32; 2]> = (0..23_u16)
        .flat_map(|row| {
            (0..23_u16).map(move |column| {
                [
                    f32::from(column) / 20.0 - 0.05,
                    f32::from(row) / 20.0 - 0.05,
                ]
            })
        })
        .collect();
    for (name, shape) in shapes {
        let mut together = vec![None; places.len()];
        shape().points_at(&places, &mut together);
        let alone = shape();
        for (place, found) in places.iter().zip(&together) {
            assert_eq!(*found, alone.point_at(*place), "{name} at {place:?}");
        }
        assert!(
            together.iter().flatten().count() > places.len() / 4,
            "{name}"
        );
    }
}
