// The vertices a record's points become.

use super::{
    builder::{MeshBuilder, MeshVertex},
    clip::Corner,
    placement::{MeshPlacement, MeshTarget, Point},
    shade::Shade,
};

// How a record colours its points, and where its target shows them.
pub(super) struct RecordVertices<'s> {
    shade: Shade<'s>,
    turn: Option<([f32; 4], [f32; 2])>,
    target: MeshTarget,
    pub(super) depth: f32,
}

impl<'s> RecordVertices<'s> {
    pub(super) fn new(
        shade: Shade<'s>,
        placement: &MeshPlacement,
        target: MeshTarget,
        depth: f32,
    ) -> Self {
        Self {
            shade,
            turn: placement.turn,
            target,
            depth,
        }
    }

    // Appends the vertices of a ring's `points`, all at `coverage`: one colour
    // for all of them unless the record has a gradient.
    pub(super) fn lay_ring(&self, points: &[Point], coverage: f32, builder: &mut MeshBuilder) {
        let MeshBuilder {
            vertices,
            translucent,
            ..
        } = builder;
        if let (Shade::Solid(_), Some(&first)) = (&self.shade, points.first()) {
            let color = self.color(first, coverage, translucent);
            vertices.extend(points.iter().map(|&at| MeshVertex {
                position: self.position(at),
                color,
            }));
        } else {
            vertices.extend(
                points
                    .iter()
                    .map(|&at| self.vertex(Corner { at, coverage }, translucent)),
            );
        }
    }

    // The vertices of a slice's side. The outer two show nothing, so they need
    // no colour.
    pub(super) fn side(
        &self,
        [upper, high, low, lower]: [Point; 4],
        coverage: f32,
        translucent: &mut bool,
    ) -> [MeshVertex; 4] {
        let color = self.color(high, coverage, translucent);
        let low_color = match self.shade {
            Shade::Solid(_) => color,
            Shade::Gradient { .. } => self.color(low, coverage, translucent),
        };
        [
            (upper, [0; 4]),
            (high, color),
            (low, low_color),
            (lower, [0; 4]),
        ]
        .map(|(at, color)| MeshVertex {
            position: self.position(at),
            color,
        })
    }

    pub(super) fn vertex(&self, corner: Corner, translucent: &mut bool) -> MeshVertex {
        MeshVertex {
            position: self.position(corner.at),
            color: self.color(corner.at, corner.coverage, translucent),
        }
    }

    fn color(&self, at: Point, coverage: f32, translucent: &mut bool) -> [u8; 4] {
        let color = self.shade.at(at);
        *translucent |= color[3] < 1.0;
        premultiplied(color, coverage)
    }

    fn position(&self, at: Point) -> [f32; 3] {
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
            self.depth,
        ]
    }
}

// `color` over `coverage` of a pixel, premultiplied, in 8 bits a channel.
fn premultiplied(color: [f32; 4], coverage: f32) -> [u8; 4] {
    let alpha = color[3] * coverage.clamp(0.0, 1.0);
    [color[0] * alpha, color[1] * alpha, color[2] * alpha, alpha]
        .map(|value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}
