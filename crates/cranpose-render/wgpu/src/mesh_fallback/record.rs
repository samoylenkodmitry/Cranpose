// A record laid out as rings of points and the strips between them.

use cranpose_ui_graphics::{
    FRAGMENT_KIND_ARC, FRAGMENT_KIND_FILL, FRAGMENT_KIND_LINE, FRAGMENT_KIND_STROKE,
    FRAGMENT_KIND_TRAPEZOID, ShapeRecordBody, ShapeRecordCurve,
};

use super::{
    builder::{Join, MeshBuilder, RESTART, RingSpan, index_after, zigzag},
    clip::{Beyond, CUT_CORNERS, ClipRelation, Corner},
    placement::{MeshPlacement, Point, record_edges},
    record_vertices::RecordVertices,
    rounded_ring::{RoundedRect, corner_steps},
    slice::{LaidSide, Slice},
};

// One record being laid out.
pub(super) struct Record<'b, 's> {
    pub(super) builder: &'b mut MeshBuilder,
    pub(super) placement: &'s MeshPlacement,
    pub(super) vertices: RecordVertices<'s>,
    // The side at which a slice of the same path fill ended.
    pub(super) side: Option<LaidSide>,
}

impl Record<'_, '_> {
    pub(super) fn push(&mut self, body: &ShapeRecordBody, curve: &ShapeRecordCurve) {
        match cranpose_ui_graphics::record_fragment_kind(body.flags) {
            FRAGMENT_KIND_FILL => self.fill(body, curve),
            FRAGMENT_KIND_STROKE => self.stroke(body, curve),
            FRAGMENT_KIND_LINE => self.line(body, curve),
            FRAGMENT_KIND_TRAPEZOID => Slice::of(body, curve, self.placement).lay(self),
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
        let rect = record_edges(body, self.placement);
        let radii = self.radii(body, curve);
        let steps = corner_steps(&radii);
        let (inset, coverage) = thin_inset(rect);
        let edges = RoundedRect { rect, radii, steps };
        let core = self.outline(coverage, edges, -inset);
        let outer = self.outline(0.0, edges, 0.5);
        self.commit(&[Join::Fan(core), Join::Strip(core, outer, true)]);
    }

    fn stroke(&mut self, body: &ShapeRecordBody, curve: &ShapeRecordCurve) {
        // The rect reaches the stroke's outer edge; its inner edge lies a
        // stroke width inside, and the outline half a width inside.
        let rect = record_edges(body, self.placement);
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
            let outer = RoundedRect {
                rect,
                radii: outer_radii,
                steps,
            };
            let inner = RoundedRect {
                rect: inner_rect,
                radii: inner_radii,
                steps,
            };
            let outer_edge = self.outline(0.0, outer, 0.5);
            let outer_core = self.outline(1.0, outer, -0.5);
            let inner_core = self.outline(1.0, inner, 0.5);
            let inner_edge = self.outline(0.0, inner, -0.5);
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
            let line = RoundedRect {
                rect: line_rect,
                radii: outline,
                steps,
            };
            let outer = self.outline(0.0, line, 0.5);
            let middle = self.outline(width, line, 0.0);
            let inner = self.outline(0.0, line, -0.5);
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
    pub(super) fn ring(&mut self, coverage: f32, fill: impl FnOnce(&mut Vec<Point>)) -> usize {
        let start = self.builder.points.len();
        fill(&mut self.builder.points);
        self.close_ring(start, coverage)
    }

    // Appends as a ring the outline of `edges` moved out by `grow`.
    fn outline(&mut self, coverage: f32, edges: RoundedRect, grow: f32) -> usize {
        let start = self.builder.points.len();
        edges.outline(grow, &mut self.builder.arcs, &mut self.builder.points);
        self.close_ring(start, coverage)
    }

    fn close_ring(&mut self, start: usize, coverage: f32) -> usize {
        self.builder.rings.push(RingSpan {
            start,
            end: self.builder.points.len(),
            coverage,
        });
        self.builder.rings.len() - 1
    }

    // Draws the rings appended since the record began, joined as `joins`
    // say: each ring point one vertex. Where the placement's clip cuts the
    // record, the triangles that cross it are clipped one at a time.
    pub(super) fn commit(&mut self, joins: &[Join]) {
        let points = std::mem::take(&mut self.builder.points);
        let rings = std::mem::take(&mut self.builder.rings);
        let clip = self.placement.cutting_clip();
        match clip.map(|clip| (clip, ClipRelation::of_points(&points, clip))) {
            None | Some((_, ClipRelation::Inside)) => self.commit_whole(&points, &rings, joins),
            Some((clip, ClipRelation::Crossing)) => {
                self.commit_clipped((&points, &rings), joins, clip);
            }
            Some((_, ClipRelation::Outside)) => {}
        }
        self.builder.points = points;
        self.builder.points.clear();
        self.builder.rings = rings;
        self.builder.rings.clear();
    }

    fn commit_whole(&mut self, points: &[Point], rings: &[RingSpan], joins: &[Join]) {
        self.builder.reserve(points.len());
        let base = self.lay_rings(points, rings);
        let indices = &mut self.builder.indices;
        for join in joins {
            join.strip(rings, |point| indices.push(index_after(base, point)));
            indices.push(RESTART);
        }
    }

    // Lays a vertex for each of the record's points, for which the open chunk
    // has room, and returns the index of the first.
    fn lay_rings(&mut self, points: &[Point], rings: &[RingSpan]) -> u16 {
        let base = self.builder.next_index();
        for ring in rings {
            self.vertices
                .lay_ring(&points[ring.start..ring.end], ring.coverage, self.builder);
        }
        base
    }

    // A clip mostly cuts the half pixel by which an edge is feathered: few
    // triangles cross it, and the others keep the vertices they share.
    fn commit_clipped(
        &mut self,
        (points, rings): (&[Point], &[RingSpan]),
        joins: &[Join],
        clip: [f32; 4],
    ) {
        let mut beyond = std::mem::take(&mut self.builder.beyond);
        beyond.clear();
        beyond.extend(points.iter().map(|&at| Beyond::of(at, clip)));
        // One chunk holds the points and all that the cuts add: a strip goes
        // on with the points' indices after a cut.
        let strips: usize = joins.iter().map(|join| join.points(rings)).sum();
        self.builder.reserve(points.len() + strips * CUT_CORNERS);
        let base = self.lay_rings(points, rings);
        for join in joins {
            let mut open = false;
            join.triangles(rings, |triangle| {
                let relation = Beyond::triangle(triangle.map(|point| beyond[point]));
                if matches!(relation, ClipRelation::Inside) {
                    let [first, second, third] = triangle.map(|point| index_after(base, point));
                    if !std::mem::replace(&mut open, true) {
                        self.builder.indices.extend([first, second]);
                    }
                    self.builder.indices.push(third);
                    return;
                }
                if std::mem::take(&mut open) {
                    self.builder.indices.push(RESTART);
                }
                if matches!(relation, ClipRelation::Crossing) {
                    self.cut_triangle(triangle.map(|point| corner(points, rings, point)), clip);
                }
            });
            if open {
                self.builder.indices.push(RESTART);
            }
        }
        self.builder.beyond = beyond;
    }

    // One triangle cut to `clip`, as a strip of the convex polygon left. The
    // open chunk has room for it.
    fn cut_triangle(&mut self, corners: [Corner; 3], clip: [f32; 4]) {
        let base = self.builder.next_index();
        let MeshBuilder {
            cutter,
            vertices,
            indices,
            translucent,
            ..
        } = &mut *self.builder;
        let polygon = cutter.cut(corners, clip);
        if polygon.len() < 3 {
            return;
        }
        vertices.extend(
            polygon
                .iter()
                .map(|&corner| self.vertices.vertex(corner, translucent)),
        );
        zigzag(polygon.len(), |corner| {
            indices.push(index_after(base, corner));
        });
        indices.push(RESTART);
    }
}

// The point at `point` of the record's `points`, with its ring's coverage.
fn corner(points: &[Point], rings: &[RingSpan], point: usize) -> Corner {
    Corner {
        at: points[point],
        coverage: rings
            .iter()
            .find(|ring| (ring.start..ring.end).contains(&point))
            .map_or(0.0, |ring| ring.coverage),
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
