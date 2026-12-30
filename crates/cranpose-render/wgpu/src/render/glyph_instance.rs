use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::{Color, Rect, whole};

use crate::geometry::SegmentTransform;

// The corners a glyph instance draws as a triangle strip: top-left,
// top-right, bottom-left, bottom-right.
pub(super) const GLYPH_QUAD_CORNERS: u32 = 4;

// Where the texels of a glyph start in the atlas: the left in the low 14 bits,
// the top in the next 14, then the power of two that is the side of the atlas,
// so a glyph queued before the atlas grew still finds its texels.
#[repr(transparent)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
pub(crate) struct AtlasTexels(u32);

impl AtlasTexels {
    const TOP_SHIFT: u32 = 14;
    const SIDE_SHIFT: u32 = 28;
    const LEFT_MASK: u32 = Self::MAX_SIDE - 1;
    // The longest side whose texels the bits can name.
    pub(super) const MAX_SIDE: u32 = 1 << Self::TOP_SHIFT;

    // The first texel of an atlas whose side is `side`, a power of two.
    pub(super) fn of_atlas(side: u32) -> Self {
        Self(side.ilog2() << Self::SIDE_SHIFT)
    }

    #[inline]
    pub(super) fn moved(self, left: u16, top: u16) -> Self {
        Self(self.0 + u32::from(left) + (u32::from(top) << Self::TOP_SHIFT))
    }

    // The left and top, and the share of the side that a texel is.
    fn parts(self) -> ([u32; 2], f32) {
        let left = self.0 & Self::LEFT_MASK;
        let top = (self.0 >> Self::TOP_SHIFT) & Self::LEFT_MASK;
        let side = 1_u32 << (self.0 >> Self::SIDE_SHIFT);
        ([left, top], (side as f32).recip())
    }
}

// An ink of 8 bits a channel, as a shape's colour has them. The product with the
// alpha of a layer rounds here too.
#[repr(transparent)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GlyphColor([u8; 4]);

impl GlyphColor {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn of(Color(red, green, blue, alpha): Color) -> Self {
        #[cfg(target_arch = "x86_64")]
        {
            // Pure-float rounding auto-vectorizes all four channels in SSE2
            // without per-channel saturating float-to-int guards.
            const WHOLE_FROM: f32 = whole::WHOLE_FROM;
            const WHOLE_FROM_LESS_HALF: f32 = WHOLE_FROM - 0.5;
            Self([red, green, blue, alpha].map(|channel| {
                #[expect(
                    clippy::manual_clamp,
                    reason = "f32::max/min maps NaN to 0.0 and vectorizes as SSE2 maxps/minps without clamp's NaN propagation"
                )]
                let scaled = channel.max(0.0).min(1.0) * 255.0;
                let magic = scaled + WHOLE_FROM;
                let half_up = magic - WHOLE_FROM_LESS_HALF;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "scaled is in 0..=255 so magic.to_bits() - WHOLE_FROM.to_bits() is in 0..=255"
                )]
                let whole = (magic.to_bits() - WHOLE_FROM.to_bits()) as u8;
                whole + u8::from(scaled >= half_up)
            }))
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            const HALF_DOWN: f32 = 0.5_f32.next_down();
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "the cast holds what lies outside 0 to 255 to its ends"
            )]
            Self([red, green, blue, alpha].map(|channel| (channel * 255.0 + HALF_DOWN) as u8))
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn rgb(self) -> [u8; 3] {
        [self.0[0], self.0[1], self.0[2]]
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn is_transparent(self) -> bool {
        self.0[3] == 0
    }

    fn channels(self) -> [f32; 4] {
        self.0.map(|level| f32::from(level) / 255.0)
    }
}

// One upright glyph as the glyph pipeline draws it: an instance whose four
// corners the vertex stage makes, one pixel for each texel.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GlyphInstance {
    // Where its left top corner sits.
    pub(super) place: [f32; 2],
    pub(super) texels: AtlasTexels,
    // The width and height of the quad, in pixels and in texels.
    pub(super) size: [u16; 2],
    pub(super) color: GlyphColor,
}

impl GlyphInstance {
    // The target pixels the quad covers.
    pub(crate) fn pixels(&self) -> f64 {
        let [width, height] = self.size;
        f64::from(width) * f64::from(height)
    }

    // Its left, top, right and bottom.
    #[inline]
    pub(super) fn rect(&self) -> [f32; 4] {
        let ([x, y], [width, height]) = (self.place, self.size);
        [x, y, x + f32::from(width), y + f32::from(height)]
    }

    #[inline]
    pub(super) fn moved(mut self, [dx, dy]: [f32; 2]) -> Self {
        self.place[0] += dx;
        self.place[1] += dy;
        self
    }

    // Whether `visible` shows a part of it, whose pixels are `scale` to the unit.
    pub(super) fn shows_in(&self, visible: Rect, scale: f32) -> bool {
        let [left, top, right, bottom] = self.rect();
        let logical = Rect {
            x: left / scale,
            y: top / scale,
            width: (right - left) / scale,
            height: (bottom - top) / scale,
        };
        logical.intersect(visible).is_some()
    }

    // The glyph with the corners of its texels, and of the box around their
    // centers, as shares of the atlas side. A texel's share of the side, a power
    // of two, is exact, and so are its products.
    pub(super) fn quad(&self) -> GlyphQuad {
        let ([x, y], texel) = self.texels.parts();
        let ([x, y], [width, height]) = ([x as f32, y as f32], self.size);
        let uv = [x, y, x + f32::from(width), y + f32::from(height)];
        let centers = [uv[0] + 0.5, uv[1] + 0.5, uv[2] - 0.5, uv[3] - 0.5];
        GlyphQuad {
            rect: self.rect(),
            uv: uv.map(|at| at * texel),
            uv_bounds: centers.map(|at| at * texel),
            color: self.color.channels(),
        }
    }

    // The place, the texels and the size are one attribute, whose bits the
    // vertex stage takes apart: a Mali loads each attribute in a cycle of its own.
    const ATTRIBS: [wgpu::VertexAttribute; 2] = wgpu::vertex_attr_array![
        0 => Uint32x4,
        1 => Unorm8x4
    ];

    pub(crate) fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &Self::ATTRIBS,
        }
    }

    // The part of the glyph inside `edges` (left, top, right, bottom, in its
    // own space); `None` when none of it is inside. A glyph that the edges
    // cut inside a pixel stays whole, for the scissor to cut.
    pub(crate) fn cut_to(self, edges: [f32; 4]) -> Option<Self> {
        let side = |axis: usize| {
            let size = f32::from(self.size[axis]);
            let first = (edges[axis] - self.place[axis]).max(0.0);
            let end = (edges[axis + 2] - self.place[axis]).min(size);
            (first < end).then_some([first, end - first])
        };
        let [[left, width], [top, height]] = [side(0)?, side(1)?];
        let cut = [left, top, width, height];
        if !cut.iter().all(|&length| whole::is_whole(length)) {
            return Some(self);
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "each is whole, from 0 to a side of the glyph"
        )]
        let [left_texels, top_texels, width, height] = cut.map(|length| length as u16);
        Some(Self {
            texels: self.texels.moved(left_texels, top_texels),
            size: [width, height],
            ..self.moved([left, top])
        })
    }
}

// A glyph as the turned program reads it, with the corners of its quad and
// of its texels.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct GlyphQuad {
    rect: [f32; 4],
    uv: [f32; 4],
    uv_bounds: [f32; 4],
    color: [f32; 4],
}

impl GlyphQuad {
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
        // The sides of a glyph's texels are exact shares of the atlas, so a side
        // that is not cut keeps its share.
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
    glyph: GlyphQuad,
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

    pub(crate) fn new(glyph: GlyphQuad, turn: SegmentTransform) -> Self {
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
