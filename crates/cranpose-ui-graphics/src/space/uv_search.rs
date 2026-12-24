// Where texture coordinates lie among the triangles of a mesh.

const UV_EDGE: f32 = 1.0e-4;
const MOST_CELLS_A_SIDE: usize = 64;
// The links that a search for a few places keeps on the stack.
const FEW_LINKS: usize = 32;

#[derive(Clone, Copy)]
pub(super) struct UvProbeHit {
    pub corners: [u32; 3],
    pub weights: [f32; 3],
}

// Tells `found` for each query the first triangle that covers it, and the
// next ones until it answers that it takes one.
//
// The queries lie in the cells of a grid on the texture, about one to a cell,
// so a triangle meets those near it alone.
pub(super) fn locate_uv_points(
    uvs: &[[f32; 2]],
    indices: &[u32],
    queries: &[[f32; 2]],
    found: &mut dyn FnMut(usize, UvProbeHit) -> bool,
) {
    let mut remaining = queries.len();
    if remaining == 0 {
        return;
    }
    let side = queries.len().isqrt().clamp(1, MOST_CELLS_A_SIDE);
    let cells = side * side;
    // The first query in each cell, then for each query the next one in its
    // cell.
    let mut few = [None; FEW_LINKS];
    let mut many = Vec::new();
    let links = if cells + queries.len() <= FEW_LINKS {
        &mut few[..]
    } else {
        many.resize(cells + queries.len(), None);
        &mut many[..]
    };
    for (index, &[u, v]) in queries.iter().enumerate() {
        links[cells + index] = links[cell(v, side) * side + cell(u, side)].replace(index);
    }
    for &corners in indices.as_chunks::<3>().0 {
        let [Some(a), Some(b), Some(c)] = corners.map(|corner| uvs.get(corner as usize).copied())
        else {
            continue;
        };
        let (u_lo, u_hi) = uv_span(a[0], b[0], c[0]);
        let (v_lo, v_hi) = uv_span(a[1], b[1], c[1]);
        for row in cell(v_lo, side)..=cell(v_hi, side) {
            for column in cell(u_lo, side)..=cell(u_hi, side) {
                let mut link = row * side + column;
                while let Some(index) = links[link] {
                    let query @ [u, v] = queries[index];
                    let next = cells + index;
                    let near = u >= u_lo && u <= u_hi && v >= v_lo && v <= v_hi;
                    if near
                        && let Some(weights) = weights_at([a, b, c], query)
                        && found(index, UvProbeHit { corners, weights })
                    {
                        // No later triangle meets this query.
                        links[link] = links[next];
                        remaining -= 1;
                        if remaining == 0 {
                            return;
                        }
                    } else {
                        link = next;
                    }
                }
            }
        }
    }
}

// The cell along one side that holds `place`. What lies past the texture's
// edge lies in the cell at that edge.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the cast takes what lies past an end to that end"
)]
fn cell(place: f32, side: usize) -> usize {
    ((place * side as f32) as usize).min(side - 1)
}

// How much each corner counts at the point `[u, v]` of a triangle; `None`
// outside it.
fn weights_at([[ua, va], [ub, vb], [uc, vc]]: [[f32; 2]; 3], [u, v]: [f32; 2]) -> Option<[f32; 3]> {
    let (du1, dv1, du2, dv2) = (ub - ua, vb - va, uc - ua, vc - va);
    let det = du1 * dv2 - dv1 * du2;
    if !(det * det).is_normal() {
        return None;
    }
    let inv_det = 1.0 / det;
    let (pu, pv) = (u - ua, v - va);
    let wb = (pu * dv2 - pv * du2) * inv_det;
    let wc = (du1 * pv - dv1 * pu) * inv_det;
    let wa = 1.0 - wb - wc;
    (wa >= -UV_EDGE && wb >= -UV_EDGE && wc >= -UV_EDGE).then_some([wa, wb, wc])
}

fn uv_span(a: f32, b: f32, c: f32) -> (f32, f32) {
    let lo = a.min(b).min(c);
    let hi = a.max(b).max(c);
    let pad = (hi - lo) * (4.0 * UV_EDGE) + UV_EDGE;
    (lo - pad, hi + pad)
}
