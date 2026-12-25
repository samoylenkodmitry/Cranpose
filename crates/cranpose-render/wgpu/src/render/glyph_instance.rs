use bytemuck::{Pod, Zeroable};

use crate::geometry::SegmentTransform;

// The corners a glyph instance draws as a triangle strip: top-left,
// top-right, bottom-left, bottom-right.
pub(super) const GLYPH_QUAD_CORNERS: u32 = 4;

// One glyph quad as the glyph pipeline draws it: an instance whose four
// corners the vertex stage picks from `rect` and `uv`.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GlyphInstance {
    pub(super) rect: [f32; 4],
    pub(super) uv: [f32; 4],
    pub(super) uv_bounds: [f32; 4],
    pub(super) color: [f32; 4],
}

impl GlyphInstance {
    // The target pixels the quad covers.
    pub(crate) fn pixels(&self) -> f64 {
        let [left, top, right, bottom] = self.rect;
        f64::from((right - left).max(0.0)) * f64::from((bottom - top).max(0.0))
    }

    const ATTRIBS: [wgpu::VertexAttribute; 4] = wgpu::vertex_attr_array![
        0 => Float32x4,
        1 => Float32x4,
        2 => Float32x4,
        3 => Float32x4
    ];

    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBS,
        }
    }

    // The part of the quad inside `edges` (left, top, right, bottom, in the
    // quad's own space), its atlas coordinates cut to match; `None` when
    // none of it is inside.
    pub(crate) fn clipped_to(self, edges: [f32; 4]) -> Option<Self> {
        let [x0, y0, x1, y1] = self.rect;
        let rect = [
            x0.max(edges[0]),
            y0.max(edges[1]),
            x1.min(edges[2]),
            y1.min(edges[3]),
        ];
        if rect[2] <= rect[0] || rect[3] <= rect[1] {
            return None;
        }
        if rect == self.rect {
            return Some(self);
        }
        let [u0, v0, u1, v1] = self.uv;
        let u = |x: f32| u0 + (x - x0) / (x1 - x0) * (u1 - u0);
        let v = |y: f32| v0 + (y - y0) / (y1 - y0) * (v1 - v0);
        Some(Self {
            rect,
            uv: [u(rect[0]), v(rect[1]), u(rect[2]), v(rect[3])],
            ..self
        })
    }

    // The glyph's four corners as image vertices for `crate::instant_triangles`.
    pub(crate) fn instant_corners(&self) -> [super::Vertex; 4] {
        let [left, top, right, bottom] = self.rect;
        let [u_left, v_top, u_right, v_bottom] = self.uv;
        let corner = |position: [f32; 2], uv: [f32; 2]| super::Vertex {
            position,
            color: self.color,
            uv,
            uv_bounds: self.uv_bounds,
        };
        [
            corner([left, top], [u_left, v_top]),
            corner([right, top], [u_right, v_top]),
            corner([left, bottom], [u_left, v_bottom]),
            corner([right, bottom], [u_right, v_bottom]),
        ]
    }
}

// A glyph quad of a layer drawn in place under a turn, with the turn that
// places it: glyphs of layers turned differently then share a draw, and
// every other glyph keeps [`GlyphInstance`]'s smaller layout.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct TurnedGlyph {
    glyph: GlyphInstance,
    // The turn, row-major.
    turn: [f32; 4],
    // The turn's translation in `xy`.
    translation: [f32; 4],
}

impl TurnedGlyph {
    const ATTRIBS: [wgpu::VertexAttribute; 6] = wgpu::vertex_attr_array![
        0 => Float32x4,
        1 => Float32x4,
        2 => Float32x4,
        3 => Float32x4,
        4 => Float32x4,
        5 => Float32x4
    ];

    pub(crate) fn new(glyph: GlyphInstance, turn: SegmentTransform) -> Self {
        let (linear, [x, y], _) = turn.uniform_parts();
        Self {
            glyph,
            turn: linear,
            translation: [x, y, 0.0, 0.0],
        }
    }

    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBS,
        }
    }

    // The glyph's corners as image vertices where the glyph program puts
    // them: turned and moved in the space of the viewport its batch binds,
    // which is unturned. See `crate::instant_triangles`.
    pub(crate) fn instant_corners(&self) -> [super::Vertex; 4] {
        let [a, b, c, d] = self.turn;
        self.glyph.instant_corners().map(|mut vertex| {
            let [x, y] = vertex.position;
            vertex.position = [
                a * x + b * y + self.translation[0],
                c * x + d * y + self.translation[1],
            ];
            vertex
        })
    }
}
