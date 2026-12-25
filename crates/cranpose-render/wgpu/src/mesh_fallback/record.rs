// A record laid out as rings of points and the strips between them.

use cranpose_ui_graphics::{
    FRAGMENT_KIND_ARC, FRAGMENT_KIND_FILL, FRAGMENT_KIND_LINE, FRAGMENT_KIND_STROKE,
    FRAGMENT_KIND_TRAPEZOID, ShapeRecordBody, ShapeRecordCurve,
};

use super::{
    builder::{Join, MeshBuilder, MeshVertex, RESTART, RingSpan, zigzag},
    clip::{ClipRelation, Corner, clip_polygon, clip_relation},
    placement::{MeshPlacement, MeshTarget, Point, record_edges},
    rounded_ring::{corner_steps, rounded_ring},
    shade::{Shade, paint},
};

// One record being laid out.
pub(super) struct Record<'b, 's> {
    pub(super) builder: &'b mut MeshBuilder,
    pub(super) shade: Shade<'s>,
    pub(super) placement: MeshPlacement,
    pub(super) target: MeshTarget,
    pub(super) depth: f32,
}

impl Record<'_, '_> {
    pub(super) fn push(&mut self, body: &ShapeRecordBody, curve: &ShapeRecordCurve) {
        match cranpose_ui_graphics::record_fragment_kind(body.flags) {
            FRAGMENT_KIND_FILL => self.fill(body, curve),
            FRAGMENT_KIND_STROKE => self.stroke(body, curve),
            FRAGMENT_KIND_LINE => self.line(body, curve),
            FRAGMENT_KIND_TRAPEZOID => self.trapezoid(body, curve),
            FRAGMENT_KIND_ARC => self.arc(body, curve),
            _ => {}
        }
    }

    // The corner radii in device pixels, top-left, top-right,
    // bottom-right, bottom-left, held to half the shorter side.
    fn radii(&self, body: &ShapeRecordBody, curve: &ShapeRecordCurve) -> [f32; 4] {
        let limit = (body.rect[2].min(body.rect[3]) * 0.5).max(0.0);
        curve
            .radii
            .map(|radius| radius.clamp(0.0, limit) * self.placement.scale)
    }

    fn fill(&mut self, body: &ShapeRecordBody, curve: &ShapeRecordCurve) {
        let rect = record_edges(body, &self.placement);
        let radii = self.radii(body, curve);
        let steps = corner_steps(&radii);
        let (inset, coverage) = thin_inset(rect);
        let core = self.ring(coverage, |points| {
            rounded_ring(points, rect, radii, -inset, steps);
        });
        let outer = self.ring(0.0, |points| {
            rounded_ring(points, rect, radii, 0.5, steps);
        });
        self.commit(&[Join::Fan(core), Join::Strip(core, outer, true)]);
    }

    fn stroke(&mut self, body: &ShapeRecordBody, curve: &ShapeRecordCurve) {
        // The rect reaches the stroke's outer edge; its inner edge lies a
        // stroke width inside, and the outline half a width inside.
        let rect = record_edges(body, &self.placement);
        let width = (body.stroke_width * self.placement.scale).max(0.0);
        let half = width * 0.5;
        let outline = self.radii(body, curve);
        let outer_radii = outline.map(|radius| if radius > 0.0 { radius + half } else { 0.0 });
        let steps = corner_steps(&outer_radii);
        if width >= 1.0 {
            let inner_rect = [
                rect[0] + width,
                rect[1] + width,
                (rect[2] - 2.0 * width).max(0.0),
                (rect[3] - 2.0 * width).max(0.0),
            ];
            let inner_radii = outline.map(|radius| (radius - half).max(0.0));
            let outer_edge = self.ring(0.0, |points| {
                rounded_ring(points, rect, outer_radii, 0.5, steps);
            });
            let outer_core = self.ring(1.0, |points| {
                rounded_ring(points, rect, outer_radii, -0.5, steps);
            });
            let inner_core = self.ring(1.0, |points| {
                rounded_ring(points, inner_rect, inner_radii, 0.5, steps);
            });
            let inner_edge = self.ring(0.0, |points| {
                rounded_ring(points, inner_rect, inner_radii, -0.5, steps);
            });
            self.commit(&[
                Join::Strip(outer_edge, outer_core, true),
                Join::Strip(outer_core, inner_core, true),
                Join::Strip(inner_core, inner_edge, true),
            ]);
        } else {
            // A stroke thinner than a pixel covers its share of each pixel
            // along its outline.
            let line_rect = [
                rect[0] + half,
                rect[1] + half,
                (rect[2] - width).max(0.0),
                (rect[3] - width).max(0.0),
            ];
            let outer = self.ring(0.0, |points| {
                rounded_ring(points, line_rect, outline, 0.5, steps);
            });
            let middle = self.ring(width, |points| {
                rounded_ring(points, line_rect, outline, 0.0, steps);
            });
            let inner = self.ring(0.0, |points| {
                rounded_ring(points, line_rect, outline, -0.5, steps);
            });
            self.commit(&[
                Join::Strip(outer, middle, true),
                Join::Strip(middle, inner, true),
            ]);
        }
    }

    fn line(&mut self, body: &ShapeRecordBody, curve: &ShapeRecordCurve) {
        let scale = self.placement.scale;
        let offset = self.placement.offset;
        let center = [
            ((body.arc_geometry[0] + body.arc_geometry[2]) * 0.5 + offset[0]) * scale,
            ((body.arc_geometry[1] + body.arc_geometry[3]) * 0.5 + offset[1]) * scale,
        ];
        let direction = [curve.arc_normalized[0], curve.arc_normalized[1]];
        let normal = [-direction[1], direction[0]];
        let half_length = curve.arc_normalized[2] * scale;
        let half_width = (body.stroke_width * 0.5 * scale).max(0.0);
        // Butt caps end at the ends; round and square ones reach half the
        // width past them.
        let cap_reach = if cranpose_ui_graphics::record_cap_bits(body.flags) == 0 {
            0.0
        } else {
            half_width
        };
        let reach = half_length + cap_reach;
        let quad = |points: &mut Vec<Point>, along: f32, across: f32| {
            for (a, b) in [
                (-along, -across),
                (along, -across),
                (along, across),
                (-along, across),
            ] {
                points.push([
                    center[0] + direction[0] * a + normal[0] * b,
                    center[1] + direction[1] * a + normal[1] * b,
                ]);
            }
        };
        let coverage = (half_width * 2.0).min(1.0);
        let core = self.ring(coverage, |points| {
            quad(points, (reach - 0.5).max(0.0), (half_width - 0.5).max(0.0));
        });
        let outer = self.ring(0.0, |points| quad(points, reach + 0.5, half_width + 0.5));
        self.commit(&[Join::Fan(core), Join::Strip(core, outer, true)]);
    }

    fn trapezoid(&mut self, body: &ShapeRecordBody, curve: &ShapeRecordCurve) {
        let scale = self.placement.scale;
        let offset = self.placement.offset;
        let left = (curve.arc_normalized[0] + offset[0]) * scale;
        let right = (curve.arc_normalized[1] + offset[0]) * scale;
        let top = [
            (body.arc_geometry[0] + offset[1]) * scale,
            (body.arc_geometry[1] + offset[1]) * scale,
        ];
        let bottom = [
            (body.arc_geometry[2] + offset[1]) * scale,
            (body.arc_geometry[3] + offset[1]) * scale,
        ];
        let high = [top[0].min(bottom[0]), top[1].min(bottom[1])];
        let low = [top[0].max(bottom[0]), top[1].max(bottom[1])];
        // Slices of one fill share their sides: only the top and bottom
        // edges are feathered.
        let inset = |side: usize| ((low[side] - high[side]) * 0.5).min(0.5);
        let core_top = [[left, high[0] + inset(0)], [right, high[1] + inset(1)]];
        let core_bottom = [[right, low[1] - inset(1)], [left, low[0] - inset(0)]];
        let coverage = (low[0] - high[0]).max(low[1] - high[1]).min(1.0);
        let top_edge = self.ring(0.0, |points| {
            points.extend_from_slice(&[[left, high[0] - 0.5], [right, high[1] - 0.5]]);
        });
        let core = self.ring(coverage, |points| {
            points.extend_from_slice(&core_top);
            points.extend_from_slice(&core_bottom);
        });
        let bottom_core = self.ring(coverage, |points| points.extend_from_slice(&core_bottom));
        let bottom_edge = self.ring(0.0, |points| {
            points.extend_from_slice(&[[right, low[1] + 0.5], [left, low[0] + 0.5]]);
        });
        self.commit(&[
            Join::Fan(core),
            Join::Strip(top_edge, core, false),
            Join::Strip(bottom_core, bottom_edge, false),
        ]);
    }

    fn arc(&mut self, body: &ShapeRecordBody, curve: &ShapeRecordCurve) {
        if cranpose_ui_graphics::record_is_degenerate_arc(body.flags) {
            return;
        }
        let scale = self.placement.scale;
        let offset = self.placement.offset;
        let center = [
            (body.arc_geometry[0] + offset[0]) * scale,
            (body.arc_geometry[1] + offset[1]) * scale,
        ];
        let inner = (body.arc_geometry[2] * scale).max(0.0);
        let outer = (body.arc_geometry[3] * scale).max(inner);
        let start = curve.arc_normalized[0];
        let sweep = curve.arc_normalized[1].clamp(0.0, std::f32::consts::TAU);
        if sweep <= 0.0 || outer <= 0.0 {
            return;
        }
        let closed = sweep >= std::f32::consts::TAU - 1.0e-4;
        let steps = ((sweep * outer / 4.0).ceil() as usize).clamp(2, 96);
        let count = if closed { steps } else { steps + 1 };
        let arc_ring = move |points: &mut Vec<Point>, radius: f32| {
            let radius = radius.max(0.0);
            points.extend((0..count).map(|step| {
                let angle = start + sweep * step as f32 / steps as f32;
                [
                    center[0] + angle.cos() * radius,
                    center[1] + angle.sin() * radius,
                ]
            }));
        };
        let width = outer - inner;
        let (core_out, core_in, coverage) = if width >= 1.0 {
            (outer - 0.5, inner + 0.5, 1.0)
        } else {
            let middle = (outer + inner) * 0.5;
            (middle, middle, width)
        };
        let outer_edge = self.ring(0.0, |points| arc_ring(points, outer + 0.5));
        let outer_core = self.ring(coverage, |points| arc_ring(points, core_out));
        let inner_core = self.ring(coverage, |points| arc_ring(points, core_in));
        let inner_edge = self.ring(0.0, |points| arc_ring(points, inner - 0.5));
        self.commit(&[
            Join::Strip(outer_edge, outer_core, closed),
            Join::Strip(outer_core, inner_core, closed),
            Join::Strip(inner_core, inner_edge, closed),
        ]);
    }

    // Appends a ring of points, which `fill` writes, at `coverage`, and
    // returns its index for [`Self::commit`].
    fn ring(&mut self, coverage: f32, fill: impl FnOnce(&mut Vec<Point>)) -> usize {
        let start = self.builder.points.len();
        fill(&mut self.builder.points);
        self.builder.rings.push(RingSpan {
            start,
            end: self.builder.points.len(),
            coverage,
        });
        self.builder.rings.len() - 1
    }

    // Draws the rings appended since the record began, joined as `joins`
    // say: each ring point one vertex, unless the placement's clip cuts
    // the record, whose triangles are then clipped one at a time.
    fn commit(&mut self, joins: &[Join]) {
        let points = std::mem::take(&mut self.builder.points);
        let rings = std::mem::take(&mut self.builder.rings);
        let clip = self
            .placement
            .clip
            .filter(|_| self.placement.turn.is_none());
        match clip.map(|clip| clip_relation(&points, clip)) {
            None | Some(ClipRelation::Inside) => self.commit_shared(&points, &rings, joins),
            Some(ClipRelation::Crossing) => self.commit_clipped(&points, &rings, joins),
            Some(ClipRelation::Outside) => {}
        }
        self.builder.points = points;
        self.builder.points.clear();
        self.builder.rings = rings;
        self.builder.rings.clear();
    }

    fn commit_shared(&mut self, points: &[Point], rings: &[RingSpan], joins: &[Join]) {
        self.builder.reserve(points.len());
        let base = self.builder.next_index();
        for ring in rings {
            for at in &points[ring.start..ring.end] {
                let vertex = self.vertex(Corner {
                    at: *at,
                    coverage: ring.coverage,
                });
                self.builder.vertices.push(vertex);
            }
        }
        let indices = &mut self.builder.indices;
        for join in joins {
            join.strip(rings, |point| indices.push(base + point as u16));
            indices.push(RESTART);
        }
    }

    fn commit_clipped(&mut self, points: &[Point], rings: &[RingSpan], joins: &[Join]) {
        let corner = |point: usize| {
            let coverage = rings
                .iter()
                .find(|ring| (ring.start..ring.end).contains(&point))
                .map_or(0.0, |ring| ring.coverage);
            Corner {
                at: points[point],
                coverage,
            }
        };
        for join in joins {
            join.triangles(rings, |triangle| {
                self.clipped_triangle(triangle.map(corner));
            });
        }
    }

    // One triangle cut to the placement's clip, as a strip of the convex
    // polygon left.
    fn clipped_triangle(&mut self, corners: [Corner; 3]) {
        let Some(clip) = self.placement.clip else {
            return;
        };
        let mut polygon = std::mem::take(&mut self.builder.clipped);
        polygon.clear();
        polygon.extend_from_slice(&corners);
        clip_polygon(&mut polygon, clip);
        if polygon.len() >= 3 {
            self.builder.reserve(polygon.len());
            let base = self.builder.next_index();
            for corner in &polygon {
                let vertex = self.vertex(*corner);
                self.builder.vertices.push(vertex);
            }
            let indices = &mut self.builder.indices;
            zigzag(polygon.len(), |corner| indices.push(base + corner as u16));
            indices.push(RESTART);
        }
        self.builder.clipped = polygon;
    }

    fn vertex(&mut self, corner: Corner) -> MeshVertex {
        let mut color = paint(self.shade.at(corner.at), self.placement.paint);
        self.builder.translucent |= color[3] < 1.0;
        color[3] *= corner.coverage.clamp(0.0, 1.0);
        let premultiplied = [
            color[0] * color[3],
            color[1] * color[3],
            color[2] * color[3],
            color[3],
        ];
        let at = match self.placement.turn {
            Some((turn, translation)) => [
                turn[0] * corner.at[0] + turn[1] * corner.at[1] + translation[0],
                turn[2] * corner.at[0] + turn[3] * corner.at[1] + translation[1],
            ],
            None => corner.at,
        };
        let size = self.target.size;
        let x = ((at[0] - self.target.offset[0]) / size[0]) * 2.0 - 1.0;
        let y = 1.0 - ((at[1] - self.target.offset[1]) / size[1]) * 2.0;
        MeshVertex {
            position: [x, y, self.depth],
            color: premultiplied.map(|value| (value.clamp(0.0, 1.0) * 255.0 + 0.5) as u8),
        }
    }
}

// How far a fill's covered core lies inside its edges, and the coverage
// of a fill thinner than a pixel, which covers its share of each pixel.
fn thin_inset(rect: [f32; 4]) -> (f32, f32) {
    let thinnest = rect[2].min(rect[3]);
    if thinnest >= 1.0 {
        (0.5, 1.0)
    } else {
        ((thinnest * 0.5).max(0.0), thinnest.max(0.0))
    }
}
