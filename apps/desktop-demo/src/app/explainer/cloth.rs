// A sheet of cloth that hangs from clips: a coarse grid of particles held
// together by distance constraints and stepped with position based
// dynamics, smoothed with a cubic B-spline into the finer mesh that is drawn
// and that the pointer is cast against.

use cranpose_ui::{
    space::{Mesh, TextureEdges, Vec3},
    Size,
};

use super::{grid_mesh, whole};

// Steps of the simulation each second. Frames take as many steps as fit.
const STEPS_PER_SECOND: f32 = 120.0;
// The most steps one frame takes: a frame that comes late does not stall
// the next one catching up.
const MOST_STEPS_A_FRAME: u32 = 4;
const SOLVER_ITERATIONS: u32 = 6;
// Gravity, in content pixels a second squared.
const GRAVITY: f32 = 2600.0;
// The share of its speed a particle keeps each step.
const KEEP_SPEED: f32 = 0.992;
const STRETCH_STIFFNESS: f32 = 1.0;
const SHEAR_STIFFNESS: f32 = 0.6;
const BEND_STIFFNESS: f32 = 0.18;
// How close the cloth comes to the wall behind it.
const WALL_GAP: f32 = 3.0;
// The mesh has this many points between two particles along each side.
const SMOOTHING: usize = 2;

// Where a cloth hangs and how much of it there is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ClothHang {
    // The content's size: the cloth laid flat.
    pub content: Size,
    // Where the top edge's first clip holds it, in scene pixels; the
    // viewer looks along +z.
    pub top_left: Vec3,
    // How deep the wall behind the cloth lies: the cloth stays in front.
    pub wall: f32,
    // How far the clips span along the rod. Less than the content's width
    // gathers the cloth into folds between the clips.
    pub span: f32,
    // How many clips hold the top edge, two or more.
    pub clips: usize,
    // Particles along the cloth's width and height.
    pub columns: usize,
    pub rows: usize,
}

impl ClothHang {
    // The hang's numbers bit for bit: equal bits make the same cloth.
    pub(super) fn bits(&self) -> ([u32; 7], [usize; 3]) {
        (
            [
                self.content.width.to_bits(),
                self.content.height.to_bits(),
                self.top_left.x.to_bits(),
                self.top_left.y.to_bits(),
                self.top_left.z.to_bits(),
                self.wall.to_bits(),
                self.span.to_bits(),
            ],
            [self.clips, self.columns, self.rows],
        )
    }
}

// A push of air on the cloth: a gentle breeze and the gust a button sends.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Air {
    // How strong the breeze is, in pixels a second squared.
    pub breeze: f32,
    // The gust, in pixels a second squared, toward the viewer and to the
    // right; zero for none.
    pub gust: f32,
}

#[derive(Clone, Copy)]
struct TopLink {
    a: u16,
    b: u16,
    rest: f32,
    stiffness: f32,
    total: f32,
    free_a: f32,
    free_b: f32,
}

#[derive(Clone, Copy)]
struct GridRest {
    x: f32,
    y: f32,
    diagonal: f32,
}

pub(super) struct Cloth {
    hang: ClothHang,
    rest: GridRest,
    positions: Vec<Vec3>,
    previous: Vec<Vec3>,
    // Zero for a particle a clip holds, one for a free one (only row 0 has clips).
    top_freedom: Vec<f32>,
    top_links: Vec<TopLink>,
    // Seconds of simulation the steps have not taken yet.
    owed: f32,
    time: f32,
    across: Vec<Vec3>,
    template: Mesh,
}

impl Cloth {
    pub(super) fn new(hang: ClothHang) -> Self {
        let (columns, rows) = (hang.columns.max(2), hang.rows.max(2));
        let hang = ClothHang {
            columns,
            rows,
            clips: hang.clips.max(2),
            ..hang
        };
        let rest_x = hang.content.width / (columns - 1) as f32;
        let rest_y = hang.content.height / (rows - 1) as f32;
        let rest = GridRest {
            x: rest_x,
            y: rest_y,
            diagonal: (rest_x * rest_x + rest_y * rest_y).sqrt(),
        };
        let clip_columns = clip_columns(&hang);
        let mut positions = Vec::with_capacity(columns * rows);
        let mut top_freedom = Vec::with_capacity(columns);
        for row in 0..rows {
            for column in 0..columns {
                let x = hang.top_left.x + hang.span * column as f32 / (columns - 1) as f32;
                // Pleats alternate toward and away from the wall between the
                // clips, so the gathered cloth folds the way a curtain does.
                let between = pleat(&clip_columns, column);
                let z = hang.top_left.z - 6.0 - between * 16.0;
                positions.push(Vec3::new(x, hang.top_left.y + rest_y * row as f32, z));
                if row == 0 {
                    let held = clip_columns.contains(&column);
                    top_freedom.push(if held { 0.0 } else { 1.0 });
                }
            }
        }
        let top_links = build_top_links((columns, rows), rest, &top_freedom);
        let (fine_columns, fine_rows) = fine_size(columns, rows);
        let (uvs, indices) = fine_grid(columns, rows);
        let fine_count = fine_columns * fine_rows;
        let template = Mesh::new(
            vec![[0.0, 0.0, 0.0]; fine_count],
            uvs,
            Some(vec![[0.0, 0.0, -1.0]; fine_count]),
            indices,
        )
        .expect("a grid of two or more points each way makes whole triangles")
        .with_texture_edges(TextureEdges::Outline);
        Self {
            hang,
            rest,
            previous: positions.clone(),
            positions,
            top_freedom,
            top_links,
            owed: 0.0,
            time: 0.0,
            across: Vec::with_capacity(fine_columns * rows),
            template,
        }
    }

    // Moves the cloth `seconds` on under `air`.
    pub(super) fn advance(&mut self, seconds: f32, air: Air) {
        let step = 1.0 / STEPS_PER_SECOND;
        self.owed = (self.owed + seconds).min(step * MOST_STEPS_A_FRAME as f32);
        while self.owed >= step {
            self.owed -= step;
            self.time += step;
            self.step(step, air);
        }
    }

    fn step(&mut self, seconds: f32, air: Air) {
        let height = self.hang.content.height.max(1.0);
        let top = self.hang.top_left.y;
        let dt2 = seconds * seconds;
        let (t1, t2, t3) = (self.time * 1.3, self.time * 2.1, self.time * 5.0);
        let columns = self.hang.columns;
        let has_gust = air.gust != 0.0;

        for ((position, previous), &free) in self.positions[..columns]
            .iter_mut()
            .zip(&mut self.previous[..columns])
            .zip(&self.top_freedom)
        {
            if free == 0.0 {
                *previous = *position;
                continue;
            }
            integrate_particle(position, previous, (top, height, dt2), (t1, t2, t3), air);
        }
        for (position, previous) in self.positions[columns..]
            .iter_mut()
            .zip(&mut self.previous[columns..])
        {
            if !has_gust {
                integrate_breeze_only(position, previous, (top, height, dt2), (t1, t2), air.breeze);
            } else {
                integrate_particle(position, previous, (top, height, dt2), (t1, t2, t3), air);
            }
        }

        let wall = self.hang.wall - WALL_GAP;
        let rows = self.hang.rows;
        for _ in 0..SOLVER_ITERATIONS {
            solve_top_links(&mut self.positions, &self.top_links);
            solve_free_grid(&mut self.positions, columns, rows, self.rest);
            for position in &mut self.positions {
                position.z = position.z.min(wall);
            }
        }
    }

    // The cloth as it hangs now, smoothed into a finer mesh whose texture
    // coordinates lay the content on it flat.
    pub(super) fn mesh(&mut self) -> Mesh {
        let (columns, rows) = (self.hang.columns, self.hang.rows);
        let (fine_columns, fine_rows) = fine_size(columns, rows);
        smooth_rows(&self.positions, columns, rows, &mut self.across);
        let positions = smooth_columns(&self.across, fine_columns, rows);
        let normals = grid_normals(&positions, fine_columns, fine_rows);
        self.template
            .with_vertices(positions, Some(normals))
            .expect("fine grid matches template vertex count")
    }
}

#[inline]
fn integrate_breeze_only(
    position: &mut Vec3,
    previous: &mut Vec3,
    (top, height, dt2): (f32, f32, f32),
    (t1, t2): (f32, f32),
    breeze: f32,
) {
    let p = *position;
    let prev = *previous;
    let down = ((p.y - top) / height).clamp(0.0, 1.0);
    let wander = (p.x * 0.0041 + t1).sin() * 0.6 + (p.x * 0.0073 - p.y * 0.0052 + t2).sin() * 0.4;
    let push_z = -breeze * wander * down.sqrt();
    let speed = (p - prev) * KEEP_SPEED;
    let acceleration = Vec3::new(0.0, GRAVITY, push_z);
    *previous = p;
    *position = p + speed + acceleration * dt2;
}

#[inline]
fn integrate_particle(
    position: &mut Vec3,
    previous: &mut Vec3,
    (top, height, dt2): (f32, f32, f32),
    (t1, t2, t3): (f32, f32, f32),
    air: Air,
) {
    let p = *position;
    let prev = *previous;
    let down = ((p.y - top) / height).clamp(0.0, 1.0);
    let reach = down.sqrt();
    let wander = (p.x * 0.0041 + t1).sin() * 0.6 + (p.x * 0.0073 - p.y * 0.0052 + t2).sin() * 0.4;
    let breeze = air.breeze * wander * reach;
    let (gx, gy, gz) = if air.gust != 0.0 {
        let gust_wave = 0.65 + 0.35 * (p.x * 0.006 - t3).sin();
        let gust = air.gust * reach * gust_wave;
        (gust * 0.55, -gust * 0.1, -breeze - gust)
    } else {
        (0.0, 0.0, -breeze)
    };
    let speed = (p - prev) * KEEP_SPEED;
    let acceleration = Vec3::new(gx, GRAVITY + gy, gz);
    *previous = p;
    *position = p + speed + acceleration * dt2;
}

const HALF_STRETCH: f32 = STRETCH_STIFFNESS * 0.5;
const HALF_SHEAR: f32 = SHEAR_STIFFNESS * 0.5;
const HALF_BEND: f32 = BEND_STIFFNESS * 0.5;

fn solve_top_links(positions: &mut [Vec3], links: &[TopLink]) {
    for link in links {
        let (a, b) = (link.a as usize, link.b as usize);
        let (pa, pb) = (positions[a], positions[b]);
        let delta = pb - pa;
        let distance = delta.length();
        if distance <= f32::EPSILON {
            continue;
        }
        let correction = delta * ((distance - link.rest) / distance * link.stiffness / link.total);
        positions[a] = pa + correction * link.free_a;
        positions[b] = pb - correction * link.free_b;
    }
}

#[inline]
fn relax_free(a: &mut Vec3, b: &mut Vec3, rest: f32, half_stiffness: f32) {
    let delta = *b - *a;
    let distance = delta.length();
    if distance > f32::EPSILON {
        let correction = delta * ((distance - rest) / distance * half_stiffness);
        *a = *a + correction;
        *b = *b - correction;
    }
}

// Relaxes the shared row-to-next-row constraints (horizontal stretch, vertical
// stretch, and both cell shears) in the exact row-major order.
#[inline]
fn relax_cell_core(
    (p0, p1): (&mut Vec3, &mut Vec3),
    (b0, b1): (&mut Vec3, &mut Vec3),
    rest: GridRest,
) {
    relax_free(p0, p1, rest.x, HALF_STRETCH);
    relax_free(p0, b0, rest.y, HALF_STRETCH);
    relax_free(p0, b1, rest.diagonal, HALF_SHEAR);
    relax_free(p1, b0, rest.diagonal, HALF_SHEAR);
}

fn solve_interior_row(r0: &mut [Vec3], r1: &mut [Vec3], r2: &mut [Vec3], rest: GridRest) {
    let cols = r0.len();
    let (bend_x, bend_y) = (rest.x * 2.0, rest.y * 2.0);
    let (mut p0, mut p1, mut b0) = (r0[0], r0[1], r1[0]);
    for c in 0..cols - 2 {
        let (mut p2, mut b1, mut d0) = (r0[c + 2], r1[c + 1], r2[c]);
        relax_cell_core((&mut p0, &mut p1), (&mut b0, &mut b1), rest);
        relax_free(&mut p0, &mut p2, bend_x, HALF_BEND);
        relax_free(&mut p0, &mut d0, bend_y, HALF_BEND);
        r0[c] = p0;
        r1[c] = b0;
        r2[c] = d0;
        (p0, p1, b0) = (p1, p2, b1);
    }
    let last_pair = cols - 2;
    let (mut b1, mut d0) = (r1[last_pair + 1], r2[last_pair]);
    relax_cell_core((&mut p0, &mut p1), (&mut b0, &mut b1), rest);
    relax_free(&mut p0, &mut d0, bend_y, HALF_BEND);
    r0[last_pair] = p0;
    r1[last_pair] = b0;
    r2[last_pair] = d0;
    let last = cols - 1;
    let mut d1 = r2[last];
    relax_free(&mut p1, &mut b1, rest.y, HALF_STRETCH);
    relax_free(&mut p1, &mut d1, bend_y, HALF_BEND);
    r0[last] = p1;
    r1[last] = b1;
    r2[last] = d1;
}

fn solve_penultimate_row(r0: &mut [Vec3], r1: &mut [Vec3], rest: GridRest) {
    let cols = r0.len();
    let bend_x = rest.x * 2.0;
    let (mut p0, mut p1, mut b0) = (r0[0], r0[1], r1[0]);
    for c in 0..cols - 2 {
        let (mut p2, mut b1) = (r0[c + 2], r1[c + 1]);
        relax_cell_core((&mut p0, &mut p1), (&mut b0, &mut b1), rest);
        relax_free(&mut p0, &mut p2, bend_x, HALF_BEND);
        r0[c] = p0;
        r1[c] = b0;
        (p0, p1, b0) = (p1, p2, b1);
    }
    let last_pair = cols - 2;
    let mut b1 = r1[last_pair + 1];
    relax_cell_core((&mut p0, &mut p1), (&mut b0, &mut b1), rest);
    r0[last_pair] = p0;
    r1[last_pair] = b0;
    let last = cols - 1;
    relax_free(&mut p1, &mut b1, rest.y, HALF_STRETCH);
    r0[last] = p1;
    r1[last] = b1;
}

fn solve_last_row(r0: &mut [Vec3], rest_x: f32) {
    let cols = r0.len();
    let bend_x = rest_x * 2.0;
    let (mut p0, mut p1) = (r0[0], r0[1]);
    for c in 0..cols - 2 {
        let mut p2 = r0[c + 2];
        relax_free(&mut p0, &mut p1, rest_x, HALF_STRETCH);
        relax_free(&mut p0, &mut p2, bend_x, HALF_BEND);
        r0[c] = p0;
        (p0, p1) = (p1, p2);
    }
    let last_pair = cols - 2;
    relax_free(&mut p0, &mut p1, rest_x, HALF_STRETCH);
    r0[last_pair] = p0;
    r0[last_pair + 1] = p1;
}

fn solve_narrow_grid(positions: &mut [Vec3], columns: usize, rows: usize, rest: GridRest) {
    for row in 1..rows {
        let base = row * columns;
        for col in 0..columns {
            let a = base + col;
            if col + 1 < columns {
                let (l, r) = positions.split_at_mut(a + 1);
                relax_free(&mut l[a], &mut r[0], rest.x, HALF_STRETCH);
            }
            if row + 1 < rows {
                let (l, r) = positions.split_at_mut(a + columns);
                relax_free(&mut l[a], &mut r[0], rest.y, HALF_STRETCH);
            }
            if col + 1 < columns && row + 1 < rows {
                let (l, r) = positions.split_at_mut(a + columns);
                relax_free(&mut l[a], &mut r[1], rest.diagonal, HALF_SHEAR);
                relax_free(&mut l[a + 1], &mut r[0], rest.diagonal, HALF_SHEAR);
            }
            if row + 2 < rows {
                let (l, r) = positions.split_at_mut(a + 2 * columns);
                relax_free(&mut l[a], &mut r[0], rest.y * 2.0, HALF_BEND);
            }
        }
    }
}

// Solves every free-free distance constraint (rows 1..rows) in the exact
// row-major order while keeping the moving window of particles in registers
// without an indirect link table.
fn solve_free_grid(positions: &mut [Vec3], columns: usize, rows: usize, rest: GridRest) {
    if rows < 2 {
        return;
    }
    if columns < 3 {
        solve_narrow_grid(positions, columns, rows, rest);
        return;
    }
    for row in 1..rows.saturating_sub(2) {
        let base = row * columns;
        let (r0, tail) = positions[base..base + 3 * columns].split_at_mut(columns);
        let (r1, r2) = tail.split_at_mut(columns);
        solve_interior_row(r0, r1, r2, rest);
    }
    if rows >= 3 {
        let base = (rows - 2) * columns;
        let (r0, r1) = positions[base..base + 2 * columns].split_at_mut(columns);
        solve_penultimate_row(r0, r1, rest);
    }
    let last_base = (rows - 1) * columns;
    solve_last_row(&mut positions[last_base..last_base + columns], rest.x);
}

// Row 0 springs that can touch held clips: along row 0, down to rows 1 and 2,
// and across row 0-to-1 cells. All rows below are free-free and solved directly
// in `solve_free_grid`.
fn build_top_links(
    (columns, rows): (usize, usize),
    rest: GridRest,
    top_freedom: &[f32],
) -> Vec<TopLink> {
    let index =
        |column: usize, row: usize| u16::try_from(row * columns + column).expect("cloth fits u16");
    let freedom_at = |idx: u16| -> f32 {
        let i = idx as usize;
        if i < columns {
            top_freedom[i]
        } else {
            1.0
        }
    };
    let mut top_links = Vec::new();
    let mut push = |a: (usize, usize), b: (usize, usize), link_rest: f32, stiffness: f32| {
        let (ia, ib) = (index(a.0, a.1), index(b.0, b.1));
        let (fa, fb) = (freedom_at(ia), freedom_at(ib));
        let total = fa + fb;
        if total > 0.0 {
            top_links.push(TopLink {
                a: ia,
                b: ib,
                rest: link_rest,
                stiffness,
                total,
                free_a: fa,
                free_b: fb,
            });
        }
    };
    for column in 0..columns {
        if column + 1 < columns {
            push((column, 0), (column + 1, 0), rest.x, STRETCH_STIFFNESS);
        }
        if rows > 1 {
            push((column, 0), (column, 1), rest.y, STRETCH_STIFFNESS);
        }
        if column + 1 < columns && rows > 1 {
            push((column, 0), (column + 1, 1), rest.diagonal, SHEAR_STIFFNESS);
            push((column + 1, 0), (column, 1), rest.diagonal, SHEAR_STIFFNESS);
        }
        if column + 2 < columns {
            push((column, 0), (column + 2, 0), rest.x * 2.0, BEND_STIFFNESS);
        }
        if rows > 2 {
            push((column, 0), (column, 2), rest.y * 2.0, BEND_STIFFNESS);
        }
    }
    top_links
}

// The texture coordinates and the triangles of the fine grid the cloth is
// drawn with.
fn fine_grid(columns: usize, rows: usize) -> (Vec<[f32; 2]>, Vec<u32>) {
    let (fine_columns, fine_rows) = fine_size(columns, rows);
    let mut uvs = Vec::with_capacity(fine_columns * fine_rows);
    for row in 0..fine_rows {
        for column in 0..fine_columns {
            uvs.push([
                column as f32 / (fine_columns - 1) as f32,
                row as f32 / (fine_rows - 1) as f32,
            ]);
        }
    }
    (uvs, grid_mesh::quads(fine_columns, fine_rows))
}

// The columns of the top row the clips hold, evenly spread from the first
// column to the last.
fn clip_columns(hang: &ClothHang) -> Vec<usize> {
    (0..hang.clips)
        .map(|clip| {
            let share = clip as f32 / (hang.clips - 1) as f32;
            whole::count((share * (hang.columns - 1) as f32).round())
        })
        .collect()
}

// From -1 to 1 between two clips, zero at each clip: which way the cloth
// between them first folds.
fn pleat(clips: &[usize], column: usize) -> f32 {
    let Some(next) = clips.iter().position(|&clip| clip >= column) else {
        return 0.0;
    };
    if next == 0 {
        return 0.0;
    }
    let (from, to) = (clips[next - 1], clips[next]);
    let share = (column - from) as f32 / (to - from).max(1) as f32;
    let sign = if next % 2 == 0 { 1.0 } else { -1.0 };
    // Pleats of uneven depth, as a hand hangs them.
    let depth = 0.45 + 0.55 * ((next as f32 * 12.9898).sin() * 43_758.547).fract().abs();
    sign * depth * (share * std::f32::consts::PI).sin()
}

fn fine_size(columns: usize, rows: usize) -> (usize, usize) {
    ((columns - 1) * SMOOTHING + 1, (rows - 1) * SMOOTHING + 1)
}

const EVEN_OUT: f32 = 1.0 / 6.0;
const EVEN_MID: f32 = 4.0 / 6.0;
const ODD_OUT: f32 = 0.125 / 6.0;
const ODD_IN: f32 = 2.875 / 6.0;

#[inline]
fn spline_even(prev: Vec3, curr: Vec3, next: Vec3) -> Vec3 {
    prev * EVEN_OUT + curr * EVEN_MID + next * EVEN_OUT
}

#[inline]
fn spline_odd(p_prev: Vec3, p0: Vec3, p1: Vec3, p_next2: Vec3) -> Vec3 {
    p_prev * ODD_OUT + p0 * ODD_IN + p1 * ODD_IN + p_next2 * ODD_OUT
}

// Uniform cubic B-spline refinement with `SMOOTHING == 2` along each row.
// Even samples sit at t = 0 with weights [1/6, 4/6, 1/6, 0]; odd samples
// sit at t = 0.5 with weights [1/48, 23/48, 23/48, 1/48].
fn smooth_rows(coarse: &[Vec3], columns: usize, rows: usize, out: &mut Vec<Vec3>) {
    let fine_columns = (columns - 1) * SMOOTHING + 1;
    let last = columns - 1;
    out.clear();
    out.reserve(fine_columns * rows);
    for row in 0..rows {
        let line = &coarse[row * columns..(row + 1) * columns];
        out.push(spline_even(line[0] * 2.0 - line[1], line[0], line[1]));
        for i in 0..last {
            let p0 = line[i];
            let p1 = line[i + 1];
            let p_prev = if i == 0 { p0 * 2.0 - p1 } else { line[i - 1] };
            let p_next2 = if i + 2 > last {
                p1 * 2.0 - p0
            } else {
                line[i + 2]
            };
            out.push(spline_odd(p_prev, p0, p1, p_next2));
            let next = if i + 1 < last {
                line[i + 2]
            } else {
                p1 * 2.0 - p0
            };
            out.push(spline_even(p0, p1, next));
        }
    }
}

// Uniform cubic B-spline refinement with `SMOOTHING == 2` along columns,
// written sequentially row-by-row for cache locality.
fn smooth_columns(across: &[Vec3], fine_columns: usize, rows: usize) -> Vec<[f32; 3]> {
    let fine_rows = (rows - 1) * SMOOTHING + 1;
    let last = rows - 1;
    let mut out = Vec::with_capacity(fine_columns * fine_rows);
    let row_slice = |r: usize| &across[r * fine_columns..(r + 1) * fine_columns];

    let row0 = row_slice(0);
    let row1 = row_slice(1);
    for c in 0..fine_columns {
        let p = spline_even(row0[c] * 2.0 - row1[c], row0[c], row1[c]);
        out.push([p.x, p.y, p.z]);
    }
    for r in 0..last {
        let r0 = row_slice(r);
        let r1 = row_slice(r + 1);
        if r > 0 && r + 2 < rows {
            let rm1 = row_slice(r - 1);
            let r2 = row_slice(r + 2);
            for c in 0..fine_columns {
                let p = spline_odd(rm1[c], r0[c], r1[c], r2[c]);
                out.push([p.x, p.y, p.z]);
            }
        } else {
            let rm1 = if r > 0 { Some(row_slice(r - 1)) } else { None };
            let r2 = if r + 2 < rows {
                Some(row_slice(r + 2))
            } else {
                None
            };
            for c in 0..fine_columns {
                let p_prev = rm1.map_or_else(|| r0[c] * 2.0 - r1[c], |s| s[c]);
                let p_next2 = r2.map_or_else(|| r1[c] * 2.0 - r0[c], |s| s[c]);
                let p = spline_odd(p_prev, r0[c], r1[c], p_next2);
                out.push([p.x, p.y, p.z]);
            }
        }
        if r + 1 < last {
            let r2 = row_slice(r + 2);
            for c in 0..fine_columns {
                let p = spline_even(r0[c], r1[c], r2[c]);
                out.push([p.x, p.y, p.z]);
            }
        } else {
            for c in 0..fine_columns {
                let p = spline_even(r0[c], r1[c], r1[c] * 2.0 - r0[c]);
                out.push([p.x, p.y, p.z]);
            }
        }
    }
    out
}

#[inline]
fn normal_from_tangents(a0: [f32; 3], a1: [f32; 3], d0: [f32; 3], d1: [f32; 3]) -> [f32; 3] {
    let ax = a1[0] - a0[0];
    let ay = a1[1] - a0[1];
    let az = a1[2] - a0[2];
    let dx = d1[0] - d0[0];
    let dy = d1[1] - d0[1];
    let dz = d1[2] - d0[2];
    let nx = dy * az - dz * ay;
    let ny = dz * ax - dx * az;
    let nz = dx * ay - dy * ax;
    let len_sq = nx * nx + ny * ny + nz * nz;
    if len_sq.is_normal() {
        let inv = 1.0 / len_sq.sqrt();
        [nx * inv, ny * inv, nz * inv]
    } else {
        [0.0, 0.0, -1.0]
    }
}

// Each point's normal from its neighbours across and down the grid, facing
// the viewer, who looks along +z.
fn grid_normals(positions: &[[f32; 3]], columns: usize, rows: usize) -> Vec<[f32; 3]> {
    let mut normals = Vec::with_capacity(positions.len());
    for row in 0..rows {
        let prev_row = &positions[row.saturating_sub(1) * columns..];
        let curr_row = &positions[row * columns..(row + 1) * columns];
        let next_row = &positions[(row + 1).min(rows - 1) * columns..];
        normals.push(normal_from_tangents(
            curr_row[0],
            curr_row[1],
            prev_row[0],
            next_row[0],
        ));
        for col in 1..columns - 1 {
            normals.push(normal_from_tangents(
                curr_row[col - 1],
                curr_row[col + 1],
                prev_row[col],
                next_row[col],
            ));
        }
        let last = columns - 1;
        normals.push(normal_from_tangents(
            curr_row[last - 1],
            curr_row[last],
            prev_row[last],
            next_row[last],
        ));
    }
    normals
}
