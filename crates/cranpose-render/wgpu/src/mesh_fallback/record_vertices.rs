// The vertices and indices that a record's strips become.

use super::{
    builder::{Mesh, MeshVertex},
    clip::{CUT_CORNERS, ClipRect},
    placement::{MeshPlacement, MeshTarget},
    shade::Shade,
    strips::{Corner, RESTART, zigzag},
};

// Takes a corner's place and depth to those of its vertex: times `scale`, and
// on by `start`. All four floats at once take one vector instruction a step.
#[derive(Clone, Copy)]
struct ToClipSpace {
    scale: [f32; 4],
    start: [f32; 4],
}

impl ToClipSpace {
    fn new(MeshTarget { offset, size, .. }: MeshTarget) -> Self {
        let scale = [2.0 / size[0], -2.0 / size[1], 1.0, 0.0];
        Self {
            scale,
            start: [
                -offset[0] * scale[0] - 1.0,
                -offset[1] * scale[1] + 1.0,
                0.0,
                0.0,
            ],
        }
    }

    #[inline]
    fn take(self, corner: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|lane| corner[lane] * self.scale[lane] + self.start[lane])
    }

    // For corners that lie `way` from where they say.
    fn moved(self, way: [f32; 4]) -> Self {
        Self {
            start: self.take(way),
            ..self
        }
    }
}

// How records of one placement become vertices, one after the other.
pub(super) struct RecordVertices<'s> {
    shade: Shade<'s>,
    // How far its corners lie from where they say: along both axes, and in
    // depth. The last is zero.
    moved: [f32; 4],
    turn: Option<([f32; 4], [f32; 2])>,
    clip: Option<ClipRect>,
    target: ToClipSpace,
    // What the shade gave last where it is one colour, and for the bits of what
    // coverage.
    painted: (u32, [u8; 4]),
}

impl<'s> RecordVertices<'s> {
    pub(super) fn new(placement: &MeshPlacement, target: MeshTarget) -> Self {
        Self {
            shade: Shade::Solid([0.0; 4]),
            moved: [0.0; 4],
            turn: placement.turn,
            clip: placement
                .cutting_clip()
                .map(|clip| ClipRect::new(clip, target.offset)),
            target: ToClipSpace::new(target),
            painted: (0, [0; 4]),
        }
    }

    // Goes on to a record with a shade of its own, whose corners are where
    // they say.
    pub(super) fn start(&mut self, shade: Shade<'s>) {
        self.shade = shade;
        self.painted = (0, [0; 4]);
        self.moved = [0.0; 4];
    }

    // The corners to come lie as far along both axes, and as deep, as `way`
    // says from where they say.
    pub(super) fn move_to(&mut self, [right, down, deeper]: [f32; 3]) {
        self.moved = [right, down, deeper, 0.0];
    }

    // Whether the clip leaves `corners` whole.
    pub(super) fn shows(&self, corners: &[Corner]) -> bool {
        self.clip.is_none_or(|clip| clip.holds(corners))
    }

    // Whether the clip holds all of a rect given as its left, top, right and
    // bottom.
    pub(super) fn holds(&self, rect: [f32; 4]) -> bool {
        self.clip.is_none_or(|clip| clip.holds_rect(rect))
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

    // Appends a vertex for each corner.
    fn push_vertices(&mut self, corners: &[Corner], mesh: &mut Mesh) {
        let Shade::Solid(solid) = self.shade else {
            return self.push_brushed(corners, mesh);
        };
        let Mesh {
            vertices,
            translucent,
            ..
        } = mesh;
        let mut painted = self.painted;
        let mut vertex = |coverage: f32, place: [f32; 4]| {
            let covered = coverage.to_bits();
            let color = if coverage <= 0.0 {
                [0; 4]
            } else {
                if covered != painted.0 {
                    painted = (covered, solid_bytes(solid, coverage, translucent));
                }
                painted.1
            };
            MeshVertex {
                color,
                ..bytemuck::cast(place)
            }
        };
        let corners = corners
            .iter()
            .map(|corner| bytemuck::cast::<_, [f32; 4]>(*corner));
        match self.turn {
            None => {
                let target = self.target.moved(self.moved);
                vertices.extend(corners.map(|corner| vertex(corner[3], target.take(corner))));
            }
            Some(turn) => vertices.extend(corners.map(|corner| {
                let place = turned(turn, added(corner, self.moved));
                vertex(corner[3], self.target.take(place))
            })),
        }
        self.painted = painted;
    }

    // `push_vertices` where each corner has a colour of its own.
    fn push_brushed(&self, corners: &[Corner], mesh: &mut Mesh) {
        let Mesh {
            vertices,
            translucent,
            ..
        } = mesh;
        vertices.extend(corners.iter().map(|corner| {
            let at = added(bytemuck::cast(*corner), self.moved);
            let place = self.turn.map_or(at, |turn| turned(turn, at));
            MeshVertex {
                color: if corner.coverage <= 0.0 {
                    [0; 4]
                } else {
                    bytes(self.shade.at([at[0], at[1]]), corner.coverage, translucent)
                },
                ..bytemuck::cast(self.target.take(place))
            }
        }));
    }
}

// `bytes` for a record of one colour, which asks for it once in many corners:
// the loop over them calls it.
#[inline(never)]
fn solid_bytes(solid: [f32; 4], coverage: f32, translucent: &mut bool) -> [u8; 4] {
    bytes(solid, coverage, translucent)
}

// The colour under a corner's coverage in 8 bits a channel, premultiplied.
#[inline]
fn bytes([red, green, blue, alpha]: [f32; 4], coverage: f32, translucent: &mut bool) -> [u8; 4] {
    *translucent |= alpha < 1.0;
    let alpha = alpha * coverage.min(1.0);
    [red * alpha, green * alpha, blue * alpha, alpha]
        .map(|value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

#[inline]
fn added(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    std::array::from_fn(|lane| a[lane] + b[lane])
}

// `at` under a layer's turn and its translation, as deep as it was.
#[inline]
fn turned((turn, translation): ([f32; 4], [f32; 2]), at: [f32; 4]) -> [f32; 4] {
    [
        turn[0] * at[0] + turn[1] * at[1] + translation[0],
        turn[2] * at[0] + turn[3] * at[1] + translation[1],
        at[2],
        0.0,
    ]
}
