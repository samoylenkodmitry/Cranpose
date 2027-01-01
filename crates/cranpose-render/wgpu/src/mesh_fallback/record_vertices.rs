// The vertices and indices that a record's strips become.

use super::{
    builder::{Mesh, MeshVertex},
    clip::{CUT_CORNERS, ClipRect},
    placement::{MeshPlacement, MeshTarget},
    shade::Shade,
    strips::{Corner, RESTART, zigzag},
};

// How records of one placement and one shade become vertices.
pub(super) struct RecordVertices<'s> {
    shade: Shade<'s>,
    turn: Option<([f32; 4], [f32; 2])>,
    clip: Option<ClipRect>,
    target: MeshTarget,
    // What the shade gave last where it is one colour, and for the bits of what
    // coverage.
    painted: (u32, [u8; 4]),
}

impl<'s> RecordVertices<'s> {
    pub(super) fn new(shade: Shade<'s>, placement: &MeshPlacement, target: MeshTarget) -> Self {
        Self {
            shade,
            turn: placement.turn,
            clip: placement.cutting_clip().map(ClipRect::new),
            target,
            painted: (0, [0; 4]),
        }
    }

    // Whether the clip leaves `corners` whole.
    pub(super) fn shows(&self, corners: &[Corner]) -> bool {
        self.clip.is_none_or(|clip| clip.holds(corners))
    }

    // Draws `strips` between `corners`, each corner one vertex. Where the clip
    // cuts them, the triangles that cross it are cut one at a time.
    pub(super) fn lay(&mut self, corners: &[Corner], strips: &[u16], mesh: &mut Mesh) {
        match self.clip {
            Some(clip) if !clip.holds(corners) => {
                if !clip.misses(corners) {
                    self.lay_cut(corners, strips, clip, mesh);
                }
            }
            _ => self.lay_whole(corners, strips, mesh),
        }
    }

    // Not inline: a web page downloads each copy.
    #[inline(never)]
    pub(super) fn lay_whole(&mut self, corners: &[Corner], strips: &[u16], mesh: &mut Mesh) {
        mesh.reserve(corners.len());
        let base = mesh.next_index();
        self.push_vertices(corners, mesh);
        // [`RESTART`] is the largest index, so it stays.
        mesh.indices
            .extend(strips.iter().map(|corner| base.saturating_add(*corner)));
    }

    // A clip mostly cuts the half pixel by which an edge is feathered: few
    // triangles cross it, and the others keep the vertices they share.
    fn lay_cut(&mut self, corners: &[Corner], strips: &[u16], clip: ClipRect, mesh: &mut Mesh) {
        // One chunk holds the corners and all that the cuts add: a strip goes
        // on with the corners' indices after a cut.
        mesh.reserve(corners.len() + strips.len() * CUT_CORNERS);
        let base = mesh.next_index();
        self.push_vertices(corners, mesh);
        for strip in strips.split(|&corner| corner == RESTART) {
            let mut open = false;
            for points in strip.array_windows::<3>() {
                let triangle = points.map(|point| corners[usize::from(point)]);
                if clip.holds(&triangle) {
                    let new = if std::mem::replace(&mut open, true) {
                        2
                    } else {
                        0
                    };
                    mesh.indices
                        .extend(points[new..].iter().map(|point| base + point));
                    continue;
                }
                if std::mem::take(&mut open) {
                    mesh.indices.push(RESTART);
                }
                if !clip.misses(&triangle) {
                    let cut = clip.cut(triangle);
                    if cut.corners().len() >= 3 {
                        let first = usize::from(mesh.next_index());
                        self.push_vertices(cut.corners(), mesh);
                        zigzag(&mut mesh.indices, first, cut.corners().len());
                    }
                }
            }
            if open {
                mesh.indices.push(RESTART);
            }
        }
    }

    // Appends a vertex for each corner: all positions, then the colours, which
    // mostly take a look at the one before.
    fn push_vertices(&mut self, corners: &[Corner], mesh: &mut Mesh) {
        let first = mesh.vertices.len();
        mesh.vertices
            .extend(corners.iter().map(|corner| MeshVertex {
                position: self.position(corner),
                color: [0; 4],
            }));
        for (vertex, corner) in mesh.vertices[first..].iter_mut().zip(corners) {
            vertex.color = self.color(corner, &mut mesh.translucent);
        }
    }

    // The colour in 8 bits a channel, premultiplied. A corner that covers
    // nothing shows none.
    fn color(&mut self, corner: &Corner, translucent: &mut bool) -> [u8; 4] {
        if corner.coverage <= 0.0 {
            return [0; 4];
        }
        let covered = corner.coverage.to_bits();
        if covered != self.painted.0 || !matches!(self.shade, Shade::Solid(_)) {
            let [red, green, blue, alpha] = self.shade.at(corner.at);
            *translucent |= alpha < 1.0;
            let alpha = alpha * corner.coverage.min(1.0);
            let color = [red * alpha, green * alpha, blue * alpha, alpha]
                .map(|value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
            self.painted = (covered, color);
        }
        self.painted.1
    }

    fn position(&self, corner: &Corner) -> [f32; 3] {
        let at = corner.at;
        let at = match self.turn {
            Some((turn, translation)) => [
                turn[0] * at[0] + turn[1] * at[1] + translation[0],
                turn[2] * at[0] + turn[3] * at[1] + translation[1],
            ],
            None => at,
        };
        let MeshTarget { offset, size, .. } = self.target;
        [
            ((at[0] - offset[0]) / size[0]) * 2.0 - 1.0,
            1.0 - ((at[1] - offset[1]) / size[1]) * 2.0,
            corner.depth,
        ]
    }
}
