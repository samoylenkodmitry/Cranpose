// Records laid out as rings of corners and the strips between them.

use cranpose_ui_graphics::{
    FRAGMENT_KIND_ARC, FRAGMENT_KIND_FILL, FRAGMENT_KIND_LINE, FRAGMENT_KIND_STROKE,
    ShapeRecordBody, ShapeRecordCurve,
};

use super::{
    placement::MeshPlacement,
    rounded_ring::{RoundedRect, corner_steps},
    strips::{Corner, Rings, Strips},
};

// How far past its edges a fill or a stroke fades to nothing.
const FEATHER: f32 = 0.5;

// The bits of all that the corners of a fill or of a stroke depend on.
pub(super) type Shape = [u32; 8];

// A record, and where its placement puts it.
pub(super) struct Record<'a> {
    pub(super) body: &'a ShapeRecordBody,
    pub(super) curve: &'a ShapeRecordCurve,
    pub(super) placement: &'a MeshPlacement,
    // The rect that a fill or a stroke reaches.
    pub(super) edges: [f32; 4],
    pub(super) depth: f32,
}

impl Record<'_> {
    pub(super) fn lay(&self, strips: &mut Strips) {
        strips.depth = self.depth;
        let rings = match cranpose_ui_graphics::record_fragment_kind(self.body.flags) {
            FRAGMENT_KIND_FILL => self.fill(strips),
            FRAGMENT_KIND_STROKE => self.stroke(strips),
            FRAGMENT_KIND_LINE => self.line(strips),
            FRAGMENT_KIND_ARC => self.arc(strips),
            _ => return,
        };
        strips.join(rings);
    }

    // The left, top, right and bottom of what a fill or a stroke covers, its
    // fading edge included.
    pub(super) fn bounds(&self) -> [f32; 4] {
        let [x, y, width, height] = self.edges;
        [
            x - FEATHER,
            y - FEATHER,
            x + width.max(0.0) + FEATHER,
            y + height.max(0.0) + FEATHER,
        ]
    }

    // What the corners of a fill or of a stroke depend on, but for their
    // place. The others have none.
    pub(super) fn shape(&self) -> Option<Shape> {
        let kind = cranpose_ui_graphics::record_fragment_kind(self.body.flags);
        let stroke = match kind {
            FRAGMENT_KIND_FILL => 0.0,
            FRAGMENT_KIND_STROKE => self.body.stroke_width * self.placement.scale,
            _ => return None,
        };
        let [_, _, width, height] = self.edges;
        let [first, second, third, fourth] = self.radii();
        let lengths = [width, height, first, second, third, fourth, stroke];
        let [a, b, c, d, e, f, g] = lengths.map(f32::to_bits);
        Some([a, b, c, d, e, f, g, kind])
    }

    // The same record with its edges at the start of both axes.
    pub(super) fn at_origin(&self) -> Self {
        let [_, _, width, height] = self.edges;
        Self {
            edges: [0.0, 0.0, width, height],
            depth: 0.0,
            ..*self
        }
    }

    // The corner radii in device pixels, top-left, top-right,
    // bottom-right, bottom-left, held to half the shorter side.
    fn radii(&self) -> [f32; 4] {
        let Self { body, curve, .. } = self;
        let limit = (body.rect[2].min(body.rect[3]) * 0.5).max(0.0);
        curve
            .radii
            .map(|radius| radius.clamp(0.0, limit) * self.placement.scale)
    }

    fn fill(&self, strips: &mut Strips) -> Rings {
        let rect = self.edges;
        let radii = self.radii();
        let steps = corner_steps(&radii);
        let (inset, coverage) = thin_inset(rect);
        let edges = RoundedRect { rect, radii, steps };
        strips.outline(coverage, &edges, -inset);
        strips.outline(0.0, &edges, FEATHER);
        Rings::Filled
    }

    fn stroke(&self, strips: &mut Strips) -> Rings {
        // The rect reaches the stroke's outer edge; its inner edge lies a
        // stroke width inside, and the outline half a width inside.
        let rect = self.edges;
        let width = (self.body.stroke_width * self.placement.scale).max(0.0);
        let half = width * 0.5;
        let outline = self.radii();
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
            strips.outline(0.0, &outer, FEATHER);
            strips.outline(1.0, &outer, -FEATHER);
            strips.outline(1.0, &inner, FEATHER);
            strips.outline(0.0, &inner, -FEATHER);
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
            strips.outline(0.0, &line, FEATHER);
            strips.outline(width, &line, 0.0);
            strips.outline(0.0, &line, -FEATHER);
        }
        Rings::Closed
    }

    fn line(&self, strips: &mut Strips) -> Rings {
        let Self { body, curve, .. } = self;
        let MeshPlacement { offset, scale, .. } = *self.placement;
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
        let coverage = (half_width * 2.0).min(1.0);
        // Laid out along the line, then turned to it.
        let quad = |along: f32, across: f32| RoundedRect {
            rect: [-along, -across, 2.0 * along, 2.0 * across],
            radii: [0.0; 4],
            steps: [0; 4],
        };
        let core = quad((reach - 0.5).max(0.0), (half_width - 0.5).max(0.0));
        strips.outline(coverage, &core, 0.0);
        strips.outline(0.0, &quad(reach + 0.5, half_width + 0.5), 0.0);
        for corner in &mut strips.corners {
            let [along, across] = corner.at;
            corner.at = [
                center[0] + direction[0] * along + normal[0] * across,
                center[1] + direction[1] * along + normal[1] * across,
            ];
        }
        Rings::Filled
    }

    fn arc(&self, strips: &mut Strips) -> Rings {
        let Self { body, curve, .. } = self;
        if cranpose_ui_graphics::record_is_degenerate_arc(body.flags) {
            return Rings::Open;
        }
        let MeshPlacement { offset, scale, .. } = *self.placement;
        let center = [
            (body.arc_geometry[0] + offset[0]) * scale,
            (body.arc_geometry[1] + offset[1]) * scale,
        ];
        let inner = (body.arc_geometry[2] * scale).max(0.0);
        let outer = (body.arc_geometry[3] * scale).max(inner);
        let start = curve.arc_normalized[0];
        let sweep = curve.arc_normalized[1].clamp(0.0, std::f32::consts::TAU);
        if sweep <= 0.0 || outer <= 0.0 {
            return Rings::Open;
        }
        let closed = sweep >= std::f32::consts::TAU - 1.0e-4;
        let steps = ((sweep * outer / 4.0).ceil() as usize).clamp(2, 96);
        let count = if closed { steps } else { steps + 1 };
        let width = outer - inner;
        let (core_out, core_in, coverage) = if width >= 1.0 {
            (outer - 0.5, inner + 0.5, 1.0)
        } else {
            let middle = (outer + inner) * 0.5;
            (middle, middle, width)
        };
        let rings = [
            (outer + 0.5, 0.0),
            (core_out, coverage),
            (core_in, coverage),
            ((inner - 0.5).max(0.0), 0.0),
        ];
        strips.rings = rings.len();
        strips
            .corners
            .resize(rings.len() * count, Corner::default());
        for step in 0..count {
            let angle = start + sweep * step as f32 / steps as f32;
            let [cos, sin] = [angle.cos(), angle.sin()];
            for (ring, (radius, coverage)) in rings.into_iter().enumerate() {
                strips.corners[ring * count + step] = Corner {
                    at: [center[0] + cos * radius, center[1] + sin * radius],
                    coverage,
                    depth: strips.depth,
                };
            }
        }
        if closed { Rings::Closed } else { Rings::Open }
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
