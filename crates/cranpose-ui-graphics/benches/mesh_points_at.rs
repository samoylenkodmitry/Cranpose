// Measures `Mesh::points_at` as accessibility calls it for a page on a curved
// surface: nine points for each of 100 nodes on a sheet of 6,912 triangles.

#![allow(clippy::print_stdout, reason = "a benchmark prints its numbers")]

use std::{hint::black_box, time::Instant};

use cranpose_ui_graphics::space::Mesh;

const COLUMNS: u16 = 192;
const ROWS: u16 = 18;
const NODES: u16 = 100;
const POINTS: u16 = 9;
const FRAMES: u16 = 200;

fn main() {
    let side = usize::from(COLUMNS) + 1;
    let (mut positions, mut uvs, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for row in 0..=ROWS {
        for column in 0..=COLUMNS {
            let (u, v) = (
                f32::from(column) / f32::from(COLUMNS),
                f32::from(row) / f32::from(ROWS),
            );
            positions.push([u * 800.0, v * 600.0, (u * 5.0 + v * 3.0).sin() * 24.0]);
            uvs.push([u, v]);
        }
    }
    for row in 0..usize::from(ROWS) {
        for column in 0..usize::from(COLUMNS) {
            let first = row * side + column;
            let corners = [first, first + 1, first + side, first + side + 1]
                .map(|corner| u32::try_from(corner).expect("the sheet is small"));
            let [a, b, c, d] = corners;
            indices.extend([a, b, c, c, b, d]);
        }
    }
    let mesh = Mesh::new(positions, uvs, None, indices).expect("a sheet is a mesh");
    let places: Vec<[f32; 2]> = (0..NODES * POINTS)
        .map(|point| {
            let share = f32::from(point) / f32::from(NODES * POINTS);
            [(share * 37.0).fract(), share]
        })
        .collect();
    let mut found = vec![None; places.len()];
    // The median leaves out the frames in which the host ran another process.
    let mut times: Vec<_> = (0..FRAMES)
        .map(|_| {
            let start = Instant::now();
            mesh.points_at(black_box(&places), black_box(&mut found));
            start.elapsed()
        })
        .collect();
    times.sort_unstable();
    let median = times[times.len() / 2];
    println!(
        "mesh_points_at ({} places, {} triangles): {median:?}",
        places.len(),
        mesh.indices().len() / 3
    );
}
