// Measures successive `Mesh::with_vertices` + `Mesh::texture_plane` calls on a
// Silk-sized cloth grid (103x63 vertices, 12,648 triangles) (#2682).

#![allow(clippy::print_stdout, reason = "a benchmark prints its numbers")]

use std::{hint::black_box, time::Instant};

use cranpose_ui_graphics::space::Mesh;

const COLUMNS: usize = 103;
const ROWS: usize = 63;
const WARMUP_FRAMES: usize = 20;
const MEASURED_FRAMES: usize = 400;

fn grid_uvs_and_indices(columns: usize, rows: usize) -> (Vec<[f32; 2]>, Vec<u32>) {
    let mut uvs = Vec::with_capacity(columns * rows);
    for row in 0..rows {
        let v = row as f32 / (rows - 1) as f32;
        for col in 0..columns {
            let u = col as f32 / (columns - 1) as f32;
            uvs.push([u, v]);
        }
    }
    let mut indices = Vec::with_capacity((columns - 1) * (rows - 1) * 6);
    let stride = u32::try_from(columns).expect("grid width fits in u32");
    for row in 0..rows - 1 {
        for col in 0..columns - 1 {
            let i00 = u32::try_from(row * columns + col).expect("vertex index fits in u32");
            let i10 = i00 + 1;
            let i01 = i00 + stride;
            let i11 = i01 + 1;
            indices.extend_from_slice(&[i00, i10, i11, i00, i11, i01]);
        }
    }
    (uvs, indices)
}

struct FrameVertices {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
}

fn frame_vertices(uvs: &[[f32; 2]], phase: f32) -> FrameVertices {
    let mut positions = Vec::with_capacity(uvs.len());
    let mut normals = Vec::with_capacity(uvs.len());
    for &[u, v] in uvs {
        let ripple = (u * 5.0 + v * 3.0 + phase).sin() * 24.0 + (v - 0.5) * 14.0;
        positions.push([(u - 0.5) * 800.0 + v * 12.0, (v - 0.5) * 600.0, ripple]);
        normals.push([0.0, 0.0, -1.0]);
    }
    FrameVertices { positions, normals }
}

fn main() {
    let (uvs, indices) = grid_uvs_and_indices(COLUMNS, ROWS);
    let base = frame_vertices(&uvs, 0.0);
    let template = Mesh::new(base.positions, uvs.clone(), Some(base.normals), indices)
        .expect("grid makes a valid mesh");
    black_box(template.texture_plane());

    let mut frames: Vec<FrameVertices> = (0..WARMUP_FRAMES + MEASURED_FRAMES)
        .map(|frame| frame_vertices(&uvs, frame as f32 * 0.05))
        .collect();

    for frame in frames.drain(..WARMUP_FRAMES) {
        let derived = template
            .with_vertices(frame.positions, Some(frame.normals))
            .expect("warmup frame matches vertex count");
        black_box(derived.texture_plane());
    }

    let mut derived_meshes = Vec::with_capacity(MEASURED_FRAMES);
    let derived_combined_start = Instant::now();
    for frame in frames {
        let derived = template
            .with_vertices(frame.positions, Some(frame.normals))
            .expect("derived frame matches vertex count");
        black_box(
            derived
                .texture_plane()
                .expect("deformed grid has a texture plane"),
        );
        derived_meshes.push(derived);
    }
    let derived_combined_ns =
        derived_combined_start.elapsed().as_nanos() as f64 / MEASURED_FRAMES as f64;

    let mut fresh_meshes: Vec<Mesh> = Vec::with_capacity(MEASURED_FRAMES);
    for derived in derived_meshes {
        let (pos, norm) = derived.into_vertices();
        fresh_meshes.push(
            Mesh::new(pos, uvs.clone(), Some(norm), template.indices().to_vec())
                .expect("fresh frame matches grid"),
        );
    }
    let fresh_plane_start = Instant::now();
    for mesh in &fresh_meshes {
        black_box(
            mesh.texture_plane()
                .expect("fresh deformed grid has a texture plane"),
        );
    }
    let fresh_plane_ns = fresh_plane_start.elapsed().as_nanos() as f64 / MEASURED_FRAMES as f64;

    println!(
        "mesh_texture_plane ({COLUMNS}x{ROWS}, {} tris, {MEASURED_FRAMES} frames):",
        template.indices().len() / 3
    );
    println!(
        "  with_vertices + texture_plane: {:.3} us/frame",
        derived_combined_ns / 1000.0
    );
    println!(
        "  texture_plane (fresh mesh):    {:.3} us/frame",
        fresh_plane_ns / 1000.0
    );
}
