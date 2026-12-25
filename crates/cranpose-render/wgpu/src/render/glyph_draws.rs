use std::rc::Rc;

use bytemuck::{Pod, Zeroable};
use cranpose_ui_graphics::{Rect, whole};

use super::{
    CachedGpuTextGlyphRun, RendererPipelines, TargetRect, ViewportUniformParams, ViewportUniforms,
    confined_scissor,
};
use crate::{
    frame_graph::{BufferUpload, UploadAllocatorSpec},
    geometry::{SegmentTransform, canonicalize_device_coordinate},
    idle_pool::FrameScratch,
    instant_triangles::InstantGlyphs,
    owned::Owned,
    scissor::{target_rect_within, target_rects_overlap},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlyphExtent {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl GlyphExtent {
    pub(crate) const EMPTY: Self = Self {
        left: f32::INFINITY,
        top: f32::INFINITY,
        right: f32::NEG_INFINITY,
        bottom: f32::NEG_INFINITY,
    };

    pub(crate) fn add(&mut self, rect: [f32; 4]) {
        self.left = self.left.min(rect[0]);
        self.top = self.top.min(rect[1]);
        self.right = self.right.max(rect[2]);
        self.bottom = self.bottom.max(rect[3]);
    }
}

// Converts non-negative whole-pixel bounds `[left, top, right, bottom]` inside
// the target into a `TargetRect`.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn target_rect_from_device_bounds([left, top, right, bottom]: [f32; 4]) -> TargetRect {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "caller ensures non-negative whole target-pixel bounds within the viewport"
    )]
    let bounds = (
        left as u32,
        top as u32,
        (right - left) as u32,
        (bottom - top) as u32,
    );
    bounds
}

// Target pixels covered by an unclipped glyph run whose `covered` box
// (`[left, top, right, bottom]`) is already proven inside the target and clip.
#[cfg_attr(not(target_arch = "wasm32"), inline)]
pub(super) fn unclipped_glyph_bounds(covered: [f32; 4], offset: [f32; 2]) -> TargetRect {
    let left = whole::floor(covered[0] - offset[0]).max(0.0);
    let top = whole::floor(covered[1] - offset[1]).max(0.0);
    let right = whole::ceil(covered[2] - offset[0]);
    let bottom = whole::ceil(covered[3] - offset[1]);
    target_rect_from_device_bounds([left, top, right, bottom])
}

/// The scissor an unturned shared glyph run needs and the target pixels it
/// touches. A run whose quads all lie inside `scissor` needs none of its own,
/// which lets it share a draw with its neighbours. A turned run never needs
/// one: its quads were cut to its clip before the turn.
pub(super) fn shared_glyph_clip(
    extent: GlyphExtent,
    scissor: TargetRect,
    viewport: ViewportUniformParams,
) -> (Option<TargetRect>, TargetRect) {
    let GlyphExtent {
        left,
        top,
        right,
        bottom,
    } = extent;
    if left > right {
        return (Some(scissor), scissor);
    }
    let left = whole::floor(left - viewport.offset[0]).max(0.0);
    let top = whole::floor(top - viewport.offset[1]).max(0.0);
    let right = whole::ceil(right - viewport.offset[0]);
    let bottom = whole::ceil(bottom - viewport.offset[1]);
    let (x, y, width, height) = scissor;
    let inside = left >= x as f32
        && top >= y as f32
        && right <= (x + width) as f32
        && bottom <= (y + height) as f32;
    if !inside || right <= left || bottom <= top {
        return (Some(scissor), scissor);
    }
    (
        None,
        target_rect_from_device_bounds([left, top, right, bottom]),
    )
}

/// The corners a glyph instance draws as a triangle strip: top-left,
/// top-right, bottom-left, bottom-right.
pub(super) const GLYPH_QUAD_CORNERS: u32 = 4;

/// One glyph quad as the glyph pipeline draws it: an instance whose four
/// corners the vertex stage picks from `rect` and `uv`.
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

    /// The part of the quad inside `edges` (left, top, right, bottom, in the
    /// quad's own space), its atlas coordinates cut to match; `None` when
    /// none of it is inside.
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

/// A glyph quad of a layer drawn in place under a turn, with the turn that
/// places it: glyphs of layers turned differently then share a draw, and
/// every other glyph keeps [`GlyphInstance`]'s smaller layout.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct TurnedGlyph {
    glyph: GlyphInstance,
    /// The turn, row-major.
    turn: [f32; 4],
    /// The turn's translation in `xy`.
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

// Source for a shared glyph batch: its instanced buffer plus optional instant
// triangles laid until an atlas pipeline compiles.
#[derive(Clone, Copy)]
pub(crate) enum SharedGlyphs<'a> {
    Own(Option<&'a BufferUpload>),
    Instant {
        own: Option<&'a BufferUpload>,
        laid: InstantGlyphs<'a>,
    },
}

impl<'a> SharedGlyphs<'a> {
    pub(super) fn pick(quads: GlyphQuads, (plain, turned): (Self, Self)) -> Self {
        match quads.kind() {
            GlyphKind::Plain => plain,
            GlyphKind::Turned => turned,
        }
    }

    pub(crate) fn instances(self) -> Option<&'a BufferUpload> {
        match self {
            Self::Own(instances) | Self::Instant { own: instances, .. } => instances,
        }
    }

    // The instant triangles and instance range for a shared `step`, when
    // laid for its quads.
    pub(super) fn laid(
        self,
        step: &GlyphDrawStep<'_>,
    ) -> Option<(InstantGlyphs<'a>, std::ops::Range<u32>)> {
        match (self, step) {
            (Self::Instant { laid, .. }, GlyphDrawStep::Shared(instances, quads))
                if laid.stand_in_for(*quads) =>
            {
                Some((laid, instances.clone()))
            }
            _ => None,
        }
    }
}

/// The glyph quads a pass draws from its shared buffers: the plain ones and
/// those of layers drawn in place under a turn.
#[derive(Default)]
pub(crate) struct GlyphInstances {
    pub(crate) plain: FrameScratch<GlyphInstance>,
    pub(crate) turned: FrameScratch<TurnedGlyph>,
    behind: HeldGlyphs,
    parked: HeldGlyphs,
}

// The draws of texts that wait apart from the pass's lists, and their plain
// quads: a draw needs one run of quads in the shared buffer, so texts held
// behind the held shapes wait here, and a text appended while the pass draws
// what is held.
#[derive(Default)]
struct HeldGlyphs {
    cmds: FrameScratch<GlyphDrawCmd>,
    quads: FrameScratch<GlyphInstance>,
}

impl HeldGlyphs {
    // Moves the commands from `cmds_from` on and the plain quads from
    // `quads_from` on of the pass's lists here.
    fn take(
        &mut self,
        plain: &mut FrameScratch<GlyphInstance>,
        cmds: &mut Vec<GlyphDrawCmd>,
        (quads_from, cmds_from): (usize, usize),
    ) -> usize {
        let at = self.quads.len();
        let first = self.cmds.len();
        self.quads.extend(plain.drain(quads_from..));
        self.cmds.extend(cmds.drain(cmds_from..));
        for cmd in &mut self.cmds[first..] {
            cmd.move_quads(quads_from, at);
        }
        first
    }

    // Appends what `take` moved here to the pass's lists, in order. Returns
    // where the commands lie in `cmds`.
    fn release(
        &mut self,
        plain: &mut FrameScratch<GlyphInstance>,
        cmds: &mut Vec<GlyphDrawCmd>,
    ) -> std::ops::Range<usize> {
        let first = cmds.len();
        let at = plain.len();
        self.quads.note_len(self.quads.len());
        self.cmds.note_len(self.cmds.len());
        plain.extend(self.quads.drain(..));
        for mut cmd in self.cmds.drain(..) {
            cmd.move_quads(0, at);
            cmds.push(cmd);
        }
        first..cmds.len()
    }

    fn clear(&mut self) {
        self.cmds.clear();
        self.quads.clear();
    }
}

impl GlyphInstances {
    // How many glyphs the pass holds for a viewport turned by `turn`.
    pub(super) fn len_for(&self, turn: SegmentTransform) -> usize {
        if turn.is_identity() {
            self.plain.len()
        } else {
            self.turned.len()
        }
    }

    pub(crate) fn clear(&mut self) {
        self.plain.clear();
        self.turned.clear();
        self.behind.clear();
        self.parked.clear();
    }

    /// Ends a frame: see [`FrameScratch::end_frame`]. Passes need the
    /// most glyphs at startup, when nothing is cached yet.
    pub(crate) fn end_frame(&mut self) {
        self.plain.end_frame();
        self.turned.end_frame();
        self.behind.cmds.end_frame();
        self.behind.quads.end_frame();
        self.parked.cmds.end_frame();
        self.parked.quads.end_frame();
    }

    // Moves the commands and plain quads of the text just appended, which
    // start at `from`, to wait behind the held shapes.
    pub(crate) fn hold_behind(&mut self, cmds: &mut Vec<GlyphDrawCmd>, from: (usize, usize)) {
        let first = self.behind.take(&mut self.plain, cmds, from);
        GlyphDrawCmd::coalesce_shared_tail(&mut self.behind.cmds, 0, first);
    }

    // Whether texts wait behind the held shapes.
    pub(crate) fn holds_behind(&self) -> bool {
        !self.behind.cmds.is_empty()
    }

    // Appends the commands and quads held behind to the pass's lists, in
    // order. Returns where the commands lie in `cmds`.
    pub(crate) fn release_behind(
        &mut self,
        cmds: &mut Vec<GlyphDrawCmd>,
    ) -> std::ops::Range<usize> {
        self.behind.release(&mut self.plain, cmds)
    }

    // Sets the text just appended aside, from `from` on, while the pass draws
    // what is held: that appends the commands held behind after it.
    pub(crate) fn park(&mut self, cmds: &mut Vec<GlyphDrawCmd>, from: (usize, usize)) {
        self.parked.take(&mut self.plain, cmds, from);
    }

    // Appends the text set aside to the lists again, after what the pass
    // drew. Returns where its commands lie in `cmds`.
    pub(crate) fn unpark(&mut self, cmds: &mut Vec<GlyphDrawCmd>) -> std::ops::Range<usize> {
        self.parked.release(&mut self.plain, cmds)
    }

    /// Moves the upright quads from `from` on by `shift` (see
    /// [`PlacementData::of`]).
    pub(crate) fn shift_plain(&mut self, from: usize, [x, y]: [f32; 2]) {
        for glyph in &mut self.plain[from..] {
            glyph.rect[0] += x;
            glyph.rect[1] += y;
            glyph.rect[2] += x;
            glyph.rect[3] += y;
        }
    }
}

/// A text clip's edges in device pixels of the space its glyph quads are
/// laid out in, before a viewport transform moves them.
pub(super) fn glyph_clip_edges(clip: Rect, root_scale: f32) -> [f32; 4] {
    [
        canonicalize_device_coordinate(clip.x * root_scale),
        canonicalize_device_coordinate(clip.y * root_scale),
        canonicalize_device_coordinate((clip.x + clip.width) * root_scale),
        canonicalize_device_coordinate((clip.y + clip.height) * root_scale),
    ]
}

/// Where the glyph quads of a text are cut, in the quads' own space. Under a
/// turned viewport the cut is the text's `clip` itself, before the turn,
/// which no scissor can follow; the text then draws without one. Otherwise
/// it is the pixel edges of the text's `scissor`, its draw rect within its
/// clip: cut there, the quads cover exactly the pixels the scissor would
/// pass, with the same texels, so the text needs no scissor of its own and
/// draws in one call with its neighbours, even where a last line's
/// descenders or a glyph's padding reach past its draw rect.
pub(super) fn glyph_cut_edges(
    clip: Option<Rect>,
    scissor: TargetRect,
    viewport: ViewportUniformParams,
    root_scale: f32,
) -> Option<[f32; 4]> {
    if !viewport.transform.is_identity() {
        return clip.map(|clip| glyph_clip_edges(clip, root_scale));
    }
    let (x, y, width, height) = scissor;
    let [offset_x, offset_y] = viewport.offset;
    Some([
        x as f32 + offset_x,
        y as f32 + offset_y,
        (x + width) as f32 + offset_x,
        (y + height) as f32 + offset_y,
    ])
}

/// Which glyph pipeline draws a stretch of quads: plain quads, sampled
/// within their glyph's texel centers; plain quads on whole pixels at one
/// texel a pixel, whose samples land on those centers unclamped; or quads
/// of a layer drawn in place under a turn, which are [`TurnedGlyph`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlyphQuads {
    Plain,
    Aligned,
    Turned,
}

impl GlyphQuads {
    // The plain kind that fits a quad at `rect` in a target whose origin
    // sits at `offset`.
    pub(super) fn plain_at(rect: [f32; 4], offset: [f32; 2]) -> Self {
        if glyph_rect_aligned(rect, offset) {
            Self::Aligned
        } else {
            Self::Plain
        }
    }

    pub(super) fn kind(self) -> GlyphKind {
        match self {
            Self::Plain | Self::Aligned => GlyphKind::Plain,
            Self::Turned => GlyphKind::Turned,
        }
    }
}

// Glyph quads as a set of bits, one per `GlyphQuads`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GlyphQuadsSet(u8);

impl GlyphQuadsSet {
    pub(crate) fn with(self, quads: GlyphQuads) -> Self {
        Self(self.0 | (1 << quads as u8))
    }

    pub(crate) fn contains(self, quads: GlyphQuads) -> bool {
        self.0 & (1 << quads as u8) != 0
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Which instances a shared glyph quad reads: plain [`GlyphInstance`]s, or
/// [`TurnedGlyph`]s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlyphKind {
    Plain,
    Turned,
}

impl GlyphKind {
    pub(crate) fn index(self) -> usize {
        self as usize
    }

    fn other(self) -> Self {
        match self {
            Self::Plain => Self::Turned,
            Self::Turned => Self::Plain,
        }
    }
}

/// Whether a plain glyph quad at `rect` lands on whole pixels of a target
/// whose origin sits at `offset`: its quads hold one texel a pixel.
pub(super) fn glyph_rect_aligned(rect: [f32; 4], offset: [f32; 2]) -> bool {
    let whole = |value: f32| value.fract() == 0.0;
    whole(rect[0] - offset[0])
        && whole(rect[1] - offset[1])
        && whole(rect[2] - offset[0])
        && whole(rect[3] - offset[1])
}

#[derive(Clone)]
enum GlyphDrawSource {
    Shared {
        instance_start: u32,
        instance_count: u32,
        quads: GlyphQuads,
    },
    Retained {
        run: Rc<CachedGpuTextGlyphRun>,
        viewport: RunViewport,
        aligned: bool,
    },
}

// The viewport uniform a retained run draws under. Its depth is the depth
// of the glyph batch the run lands in, as for the batch's shared quads, so
// the opaque interiors laid down before the batch's place cannot hide it.
#[derive(Clone, Copy)]
pub(crate) enum RunViewport {
    // The viewport the run's quads sit in, before its batch is placed.
    Unplaced(ViewportUniformParams),
    // The slot claimed for it at its batch's place.
    Placed(usize),
}

#[derive(Clone)]
pub(crate) struct GlyphDrawCmd {
    atlas: Rc<Owned<wgpu::BindGroup>>,
    source: GlyphDrawSource,
    /// The scissor the text's own clip needs, `None` when its quads lie
    /// inside that clip anyway and only the batch's bound applies.
    scissor: Option<(u32, u32, u32, u32)>,
    /// Target pixels the draw can touch, for ordering it against others.
    bounds: (u32, u32, u32, u32),
}

/// One draw of a glyph batch: a stretch of shared quads, or a retained run.
pub(crate) struct GlyphDraw<'a> {
    pub(crate) atlas: &'a Rc<Owned<wgpu::BindGroup>>,
    pub(crate) scissor: Option<(u32, u32, u32, u32)>,
    pub(crate) step: GlyphDrawStep<'a>,
}

pub(crate) enum GlyphDrawStep<'a> {
    /// A stretch of the shared instances of one kind.
    Shared(std::ops::Range<u32>, GlyphQuads),
    Retained {
        run: &'a CachedGpuTextGlyphRun,
        viewport: RunViewport,
        aligned: bool,
    },
}

impl GlyphDrawStep<'_> {
    // The quads the step draws: a retained run's are plain or on whole
    // pixels.
    pub(super) fn quads(&self) -> GlyphQuads {
        match *self {
            Self::Shared(_, quads) => quads,
            Self::Retained { aligned: true, .. } => GlyphQuads::Aligned,
            Self::Retained { .. } => GlyphQuads::Plain,
        }
    }
}

/// The draws a batch's glyph commands take: consecutive shared commands with
/// one atlas and one scissor whose quads follow each other in the frame's
/// shared buffer draw as one.
pub(crate) struct GlyphDraws<'a> {
    cmds: &'a [GlyphDrawCmd],
}

impl<'a> GlyphDraws<'a> {
    pub(crate) fn new(cmds: &'a [GlyphDrawCmd]) -> Self {
        Self { cmds }
    }
}

impl<'a> Iterator for GlyphDraws<'a> {
    type Item = GlyphDraw<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let (first, rest) = self.cmds.split_first()?;
        self.cmds = rest;
        let step = match &first.source {
            GlyphDrawSource::Retained {
                run,
                viewport,
                aligned,
            } => GlyphDrawStep::Retained {
                run,
                viewport: *viewport,
                aligned: *aligned,
            },
            GlyphDrawSource::Shared {
                instance_start,
                instance_count,
                quads,
            } => {
                let mut end = instance_start + instance_count;
                while let Some((next, rest)) = self.cmds.split_first() {
                    match next.source {
                        GlyphDrawSource::Shared {
                            instance_start,
                            instance_count,
                            quads: next_quads,
                        } if instance_start == end
                            && next_quads == *quads
                            && next.scissor == first.scissor
                            && Rc::ptr_eq(&next.atlas, &first.atlas) =>
                        {
                            end += instance_count;
                            self.cmds = rest;
                        }
                        _ => break,
                    }
                }
                GlyphDrawStep::Shared(*instance_start..end, *quads)
            }
        };
        Some(GlyphDraw {
            atlas: &first.atlas,
            scissor: first.scissor,
            step,
        })
    }
}

impl GlyphDrawCmd {
    /// Keeps the draw within `slot` when its quads may reach past it.
    pub(crate) fn confine(&mut self, slot: TargetRect) {
        if !target_rect_within(self.bounds, slot) {
            self.scissor = Some(confined_scissor(self.scissor, slot));
        }
    }

    // Whether the draw takes plain quads of the shared buffer, which can wait
    // in `GlyphInstances::hold_behind`: a retained run claims a place of its
    // own, and turned quads live in a buffer of their own.
    pub(crate) fn takes_shared_plain(&self) -> bool {
        self.kind() == Some(GlyphKind::Plain)
    }

    // Merges a contiguous shared instance range of the same atlas, scissor,
    // and quad pipeline into `self`, extending its instance range and unioning
    // bounds.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn try_merge_shared_range(
        &mut self,
        (range, next_quads): (std::ops::Range<usize>, GlyphQuads),
        scissor: Option<TargetRect>,
        bounds: TargetRect,
        atlas: &Rc<Owned<wgpu::BindGroup>>,
    ) -> bool {
        let GlyphDrawSource::Shared {
            instance_start,
            instance_count,
            quads,
        } = &mut self.source
        else {
            return false;
        };
        let next_start = u32::try_from(range.start).unwrap_or(u32::MAX);
        let next_end = u32::try_from(range.end).unwrap_or(u32::MAX);
        if *instance_start + *instance_count != next_start
            || *quads != next_quads
            || self.scissor != scissor
            || !Rc::ptr_eq(&self.atlas, atlas)
        {
            return false;
        }
        *instance_count += next_end.saturating_sub(next_start);
        let left = self.bounds.0.min(bounds.0);
        let top = self.bounds.1.min(bounds.1);
        let right = (self.bounds.0 + self.bounds.2).max(bounds.0 + bounds.2);
        let bottom = (self.bounds.1 + self.bounds.3).max(bounds.1 + bounds.3);
        self.bounds = (left, top, right - left, bottom - top);
        true
    }

    // Merges a contiguous shared command of the same atlas, scissor, and quad
    // pipeline into `self`, extending its instance range and unioning bounds.
    fn try_merge_shared(&mut self, next: &Self) -> bool {
        let GlyphDrawSource::Shared {
            instance_start,
            instance_count,
            quads,
        } = next.source
        else {
            return false;
        };
        let Some(end) = instance_start.checked_add(instance_count) else {
            return false;
        };
        self.try_merge_shared_range(
            (instance_start as usize..end as usize, quads),
            next.scissor,
            next.bounds,
            &next.atlas,
        )
    }

    // Merges adjacent compatible shared commands appended at `added_start..`
    // into the preceding slice starting at `merge_floor`.
    pub(crate) fn coalesce_shared_tail(
        cmds: &mut Vec<Self>,
        merge_floor: usize,
        added_start: usize,
    ) {
        let mut write = added_start;
        for read in added_start..cmds.len() {
            if write > merge_floor {
                let (before, rest) = cmds.split_at_mut(read);
                if before[write - 1].try_merge_shared(&rest[0]) {
                    continue;
                }
            }
            if write != read {
                cmds.swap(write, read);
            }
            write += 1;
        }
        cmds.truncate(write);
    }

    // Moves the plain quads the draw reads, which start at or after `from`,
    // to start at `to` instead. Turned quads and retained runs stay.
    fn move_quads(&mut self, from: usize, to: usize) {
        if let GlyphDrawSource::Shared {
            instance_start,
            quads: GlyphQuads::Plain | GlyphQuads::Aligned,
            ..
        } = &mut self.source
        {
            let moved = (*instance_start as usize)
                .saturating_sub(from)
                .saturating_add(to);
            *instance_start = u32::try_from(moved).unwrap_or(u32::MAX);
        }
    }

    /// The quads the command draws, which pick its pipeline.
    pub(super) fn quads(&self) -> GlyphQuads {
        match &self.source {
            GlyphDrawSource::Shared { quads, .. } => *quads,
            GlyphDrawSource::Retained { aligned: true, .. } => GlyphQuads::Aligned,
            GlyphDrawSource::Retained { aligned: false, .. } => GlyphQuads::Plain,
        }
    }

    pub(crate) fn shared(
        (instances, quads): (std::ops::Range<usize>, GlyphQuads),
        scissor: Option<(u32, u32, u32, u32)>,
        bounds: (u32, u32, u32, u32),
        atlas: Rc<Owned<wgpu::BindGroup>>,
    ) -> Self {
        let start = u32::try_from(instances.start).unwrap_or(u32::MAX);
        let end = u32::try_from(instances.end).unwrap_or(u32::MAX);
        Self {
            atlas,
            source: GlyphDrawSource::Shared {
                instance_start: start,
                instance_count: end.saturating_sub(start),
                quads,
            },
            scissor,
            bounds,
        }
    }

    pub(super) fn retained(
        (run, viewport, aligned): (Rc<CachedGpuTextGlyphRun>, ViewportUniformParams, bool),
        scissor: (u32, u32, u32, u32),
        atlas: Rc<Owned<wgpu::BindGroup>>,
    ) -> Self {
        Self {
            atlas,
            source: GlyphDrawSource::Retained {
                run,
                viewport: RunViewport::Unplaced(viewport),
                aligned,
            },
            scissor: Some(scissor),
            bounds: scissor,
        }
    }

    // Claims the viewport slot of a retained run in a glyph batch placed at
    // `depth_base`, `None` in a pass without a depth buffer.
    pub(crate) fn place(
        &mut self,
        depth_base: Option<f32>,
        uniforms: &mut ViewportUniforms,
        pipelines: &RendererPipelines,
    ) {
        if let GlyphDrawSource::Retained { viewport, .. } = &mut self.source
            && let RunViewport::Unplaced(params) = *viewport
        {
            let params = match depth_base {
                Some(depth_base) => ViewportUniformParams {
                    depth_base,
                    ..params
                },
                None => params,
            };
            *viewport = RunViewport::Placed(uniforms.claim_viewport(pipelines, params));
        }
    }

    /// Target pixels the draw can touch.
    pub(crate) fn bounds(&self) -> (u32, u32, u32, u32) {
        self.bounds
    }

    // The kind of the draw's shared quads, or `None` for a retained run,
    // which draws on its own.
    fn kind(&self) -> Option<GlyphKind> {
        match self.source {
            GlyphDrawSource::Shared { quads, .. } => Some(quads.kind()),
            GlyphDrawSource::Retained { .. } => None,
        }
    }
}

/// The kind of glyph draw, turned or plain, that can move after
/// every draw of the other kind in `draws` without moving past a draw it
/// shares a pixel with: glyphs blend, so only draws that share pixels must
/// keep their order. The fewer kind is tried first, which checks fewer
/// pairs. `None` when neither can move, a retained run is among them, or
/// the kinds do not change back and forth.
pub(crate) fn movable_glyph_kind<T>(
    draws: &[T],
    kind: impl Fn(&T) -> Option<GlyphKind>,
    bounds: impl Fn(&T) -> TargetRect,
) -> Option<GlyphKind> {
    let mut turned = 0;
    for draw in draws {
        turned += usize::from(kind(draw)? == GlyphKind::Turned);
    }
    let changes = draws
        .windows(2)
        .filter(|pair| kind(&pair[0]) != kind(&pair[1]))
        .count();
    if changes < 2 {
        return None;
    }
    let fewer = if turned * 2 < draws.len() {
        GlyphKind::Turned
    } else {
        GlyphKind::Plain
    };
    [fewer, fewer.other()].into_iter().find(|&moved| {
        draws.iter().enumerate().all(|(index, draw)| {
            kind(draw) != Some(moved)
                || draws[index + 1..].iter().all(|later| {
                    kind(later) == Some(moved) || !target_rects_overlap(bounds(draw), bounds(later))
                })
        })
    })
}

/// Moves a glyph batch's retained runs after its shared quads, each in its
/// order, when no run shares a pixel with a shared draw after it: the
/// shared quads around a run, which follow each other in the frame's
/// buffer, then draw at once. A card's body text, a retained run between
/// its title and its labels, split them into two draws. Returns how many
/// shared draws lead the batch, none when its runs keep their places;
/// `moved` is scratch.
pub(crate) fn defer_retained_glyph_runs(
    cmds: &mut [GlyphDrawCmd],
    moved: &mut Vec<GlyphDrawCmd>,
) -> usize {
    let retained = |cmd: &GlyphDrawCmd| cmd.kind().is_none();
    let shared = cmds.iter().filter(|cmd| !retained(cmd)).count();
    if cmds[..shared].iter().all(|cmd| !retained(cmd)) {
        return shared;
    }
    let deferrable = cmds.iter().enumerate().all(|(index, cmd)| {
        !retained(cmd)
            || cmds[index + 1..]
                .iter()
                .all(|later| retained(later) || !target_rects_overlap(cmd.bounds(), later.bounds()))
    });
    if !deferrable {
        return 0;
    }
    move_kind_last(cmds, None, moved);
    shared
}

/// Moves a glyph batch's draws of the kind [`movable_glyph_kind`] picks
/// after those of the other kind, each kind in its order, so each draws
/// once instead of once per change between them. `moved` is scratch.
pub(crate) fn group_glyph_kinds(cmds: &mut [GlyphDrawCmd], moved: &mut Vec<GlyphDrawCmd>) {
    if let Some(kind) = movable_glyph_kind(cmds, GlyphDrawCmd::kind, GlyphDrawCmd::bounds) {
        move_kind_last(cmds, Some(kind), moved);
    }
}

// Moves the draws of `kind` after the others, each part in its order;
// `moved` is scratch. Out of line: most batches keep their order.
#[inline(never)]
fn move_kind_last(
    cmds: &mut [GlyphDrawCmd],
    kind: Option<GlyphKind>,
    moved: &mut Vec<GlyphDrawCmd>,
) {
    moved.clear();
    let mut kept = 0;
    for read in 0..cmds.len() {
        if cmds[read].kind() == kind {
            moved.push(cmds[read].clone());
        } else {
            if kept != read {
                cmds.swap(kept, read);
            }
            kept += 1;
        }
    }
    for (slot, cmd) in cmds[kept..].iter_mut().zip(moved.drain(..)) {
        *slot = cmd;
    }
}

pub(super) fn glyph_instance_spec() -> UploadAllocatorSpec {
    UploadAllocatorSpec::vertex("Glyph Instance Buffer", size_of::<GlyphInstance>() as u64)
}

pub(super) fn turned_glyph_spec() -> UploadAllocatorSpec {
    UploadAllocatorSpec::vertex(
        "Turned Glyph Instance Buffer",
        size_of::<TurnedGlyph>() as u64,
    )
}

#[cfg(test)]
#[path = "tests/glyph_kind_tests.rs"]
mod tests;
