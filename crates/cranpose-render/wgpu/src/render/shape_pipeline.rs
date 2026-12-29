use std::{borrow::Cow, hash::Hash};

use cranpose_ui_graphics::{
    BlendMode, FRAGMENT_KIND_ARC, FRAGMENT_KIND_FILL, FRAGMENT_KIND_LINE, FRAGMENT_KIND_STROKE,
    FRAGMENT_KIND_TRAPEZOID, RecordSegment, framework_shaders, whole,
};

use super::{
    DEPTH_FORMAT, PassDepth, blend_state_for_mode, create_render_pipeline_logged,
    supported_blend_mode,
};
use crate::{
    ablation::ShapeAblation,
    geometry::SegmentTransform,
    record_columns::record_vertex_layouts,
    run_store::RunBufferMode,
    shaders,
    shared_shader::{ShaderCode, SharedShader},
    side_columns::side_vertex_layouts,
};

mod packed_shape_key;
pub(crate) use packed_shape_key::PackedShapeKey;

/// The shape shader's source for `mode`, built when its module is parsed.
pub(super) fn shape_shader(
    device: &wgpu::Device,
    adapter_backend: wgpu::Backend,
    uniform_layout: &wgpu::BindGroupLayout,
    run_store: &crate::run_store::RunStore,
) -> SharedShader {
    SharedShader::new(
        device,
        adapter_backend,
        "Shape Shader",
        shape_shader_code(run_store.mode()),
        &[Some(uniform_layout), Some(run_store.layout())],
    )
    .with_vulkan_bindings(&[(0, &[0]), (1, &[1, 2, 3])])
}

fn shape_shader_code(mode: RunBufferMode) -> ShaderCode {
    if mode.trig_fill.is_some() {
        ShaderCode::wgsl(|| Cow::Owned(framework_shaders::filling_shape_wgsl()))
    } else if mode.storage {
        ShaderCode::wgsl(|| Cow::Owned(framework_shaders::storage_shape_wgsl()))
    } else {
        shaders::SHAPE
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub(crate) enum RunTier {
    Store = 0,
    Arena = 1,
    Either = 2,
}

const VARIANT_NO_BRUSH: u32 = 0xff;
const VARIANT_BRUSH_SHIFT: u32 = 8;
const VARIANT_SOLID_BIT: u32 = 1 << 16;
const VARIANT_CLIP_SHIFT: u32 = 17;
const VARIANT_CLIP_MASK: u32 = 0b11 << VARIANT_CLIP_SHIFT;
const VARIANT_INTERIOR_BIT: u32 = 1 << 19;
const VARIANT_DITHER_BIT: u32 = 1 << 20;
const VARIANT_ABLATE_MATERIAL_BIT: u32 = 1 << 21;
const VARIANT_ABLATE_FILL_BIT: u32 = 1 << 22;
const VARIANT_ABLATE_MASK: u32 = VARIANT_ABLATE_MATERIAL_BIT | VARIANT_ABLATE_FILL_BIT;

#[derive(Clone, Copy)]
pub(crate) struct ShapeVariantParts {
    pub(crate) kinds: u8,
    pub(crate) brush: Option<u8>,
    pub(crate) solid: bool,
    pub(crate) clip: SegmentClip,
    pub(crate) interior: bool,
    pub(crate) dither: bool,
    pub(crate) ablation: ShapeAblation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ShapeVariant(u32);

// The entry points of a variant that draws fills alone, flat and under no
// clip that its fragments test: a solid brush, and a gradient between two
// stops from the vertices.
const FLAT_FILL_ENTRIES: [(&str, &str); 2] = [
    ("vs_record_plain_fill", "fs_plain_fill"),
    ("vs_record_dithered_fill", "fs_dithered_fill"),
];

/// The entry points of a variant that draws slices of path fills alone and
/// flat: a solid brush, and a gradient between two stops from the vertices.
const SLICE_ENTRIES: [(&str, &str); 2] = [
    ("vs_side_slice", "fs_slice"),
    ("vs_side_gradient_slice", "fs_gradient_slice"),
];

const ALL_SHAPE_KINDS: u8 =
    (1 << FRAGMENT_KIND_FILL) | (1 << FRAGMENT_KIND_STROKE) | (1 << FRAGMENT_KIND_ARC) | LINE_KINDS;

/// The kinds the shader draws from line records: segments, and slices of
/// path fills. A variant compiles in the code of only those it draws.
pub(crate) const LINE_KINDS: u8 = (1 << FRAGMENT_KIND_LINE) | TRAPEZOID_KIND;

const TRAPEZOID_KIND: u8 = 1 << FRAGMENT_KIND_TRAPEZOID;

fn variant_kinds(kinds: u8) -> u8 {
    if kinds.count_ones() <= 1 {
        kinds
    } else {
        (ALL_SHAPE_KINDS & !LINE_KINDS) | (kinds & LINE_KINDS)
    }
}

impl ShapeVariant {
    #[inline]
    pub(crate) const fn from_parts(parts: ShapeVariantParts) -> Self {
        let brush = match parts.brush {
            Some(brush) => brush as u32,
            None => VARIANT_NO_BRUSH,
        };
        let clip = match parts.clip {
            SegmentClip::Untested => 0,
            SegmentClip::Tested => 1,
            SegmentClip::Rounded => 2,
        };
        Self(
            (parts.kinds as u32)
                | (brush << VARIANT_BRUSH_SHIFT)
                | ((parts.solid as u32) << 16)
                | (clip << VARIANT_CLIP_SHIFT)
                | ((parts.interior as u32) << 19)
                | ((parts.dither as u32) << 20)
                | ((parts.ablation.material as u32) << 21)
                | ((parts.ablation.fill as u32) << 22),
        )
    }

    #[inline]
    pub(super) fn brush(self) -> Option<u8> {
        let raw = self.0.to_le_bytes()[1];
        (u32::from(raw) != VARIANT_NO_BRUSH).then_some(raw)
    }

    #[inline]
    pub(super) fn solid(self) -> bool {
        self.0 & VARIANT_SOLID_BIT != 0
    }

    #[inline]
    pub(super) fn clip(self) -> SegmentClip {
        match (self.0 & VARIANT_CLIP_MASK) >> VARIANT_CLIP_SHIFT {
            0 => SegmentClip::Untested,
            1 => SegmentClip::Tested,
            _ => SegmentClip::Rounded,
        }
    }

    #[inline]
    pub(super) fn interior(self) -> bool {
        self.0 & VARIANT_INTERIOR_BIT != 0
    }

    #[inline]
    pub(super) fn dither(self) -> bool {
        self.0 & VARIANT_DITHER_BIT != 0
    }

    #[inline]
    pub(super) fn ablation(self) -> ShapeAblation {
        ShapeAblation {
            material: self.0 & VARIANT_ABLATE_MATERIAL_BIT != 0,
            fill: self.0 & VARIANT_ABLATE_FILL_BIT != 0,
        }
    }

    #[inline]
    const fn with_clip(self, clip: SegmentClip) -> Self {
        let bits = match clip {
            SegmentClip::Untested => 0,
            SegmentClip::Tested => 1,
            SegmentClip::Rounded => 2,
        };
        Self((self.0 & !VARIANT_CLIP_MASK) | (bits << VARIANT_CLIP_SHIFT))
    }

    #[inline]
    const fn with_ablation(self, ablation: ShapeAblation) -> Self {
        Self(
            (self.0 & !VARIANT_ABLATE_MASK)
                | ((ablation.material as u32) << 21)
                | ((ablation.fill as u32) << 22),
        )
    }

    #[inline]
    const fn with_kinds(self, kinds: u8) -> Self {
        Self((self.0 & !0xff) | (kinds as u32))
    }

    /// Every kind but slices of path fills, which only a segment holding
    /// them compiles in.
    const GENERAL: Self = Self::from_parts(ShapeVariantParts {
        kinds: ALL_SHAPE_KINDS & !TRAPEZOID_KIND,
        brush: None,
        solid: false,
        clip: SegmentClip::Tested,
        interior: true,
        dither: false,
        ablation: ShapeAblation {
            material: false,
            fill: false,
        },
    });

    /// The variant `segment` draws with. `vertex_gradients` says a rect
    /// fill may take its gradient from its vertices here; a segment of
    /// slices of path fills may wherever it is drawn `flat`. Under a rounded
    /// clip the variant keeps the general entry points, which carry the
    /// clip's radius to the fragment, but compiles in only the segment's
    /// kinds and brush: the general program with every kind and brush is
    /// twice the code (Mali-G76: 108-115 ms to compile or link, the
    /// specialized ones 22-62).
    pub(crate) fn of_segment(
        segment: &RecordSegment,
        clip: SegmentClip,
        ablation: ShapeAblation,
        laid: bool,
        (flat, vertex_gradients): (bool, bool),
    ) -> Self {
        if !shape_variants_enabled() {
            let kinds = if segment.kinds == TRAPEZOID_KIND {
                TRAPEZOID_KIND
            } else {
                Self::GENERAL.kinds()
            };
            return Self::GENERAL
                .with_kinds(kinds)
                .with_ablation(ablation)
                .clipped_by(clip);
        }
        let vertex_gradients = if segment.kinds == TRAPEZOID_KIND {
            flat
        } else {
            vertex_gradients
        };
        let gradient = segment.gradient || (segment.vertex_gradient && !vertex_gradients);
        Self::from_parts(ShapeVariantParts {
            kinds: variant_kinds(segment.kinds),
            brush: gradient
                .then(|| segment.uniform_brush())
                .flatten()
                .map(|brush| brush as u8),
            solid: !gradient,
            clip,
            // A rounded clip's corners are not opaque: no interior path.
            interior: clip != SegmentClip::Rounded
                && gradient
                && segment.interiors
                && !(laid && segment.occluders && !segment.bare_interiors),
            dither: segment.vertex_gradient && vertex_gradients,
            ablation,
        })
    }

    /// The one kind the variant draws, as the shader's packed kind names
    /// it: a slice of a path fill is a line record.
    fn kind(self) -> Option<u8> {
        let kinds = self.kinds();
        (kinds.count_ones() == 1).then(|| match kinds.trailing_zeros() {
            FRAGMENT_KIND_TRAPEZOID => FRAGMENT_KIND_LINE as u8,
            kind => kind as u8,
        })
    }

    // Whether every record that the variant draws takes its colour from
    // flat values and the fragment position alone: a solid brush, undithered.
    pub(crate) fn shades_flat(self) -> bool {
        self.solid() && !self.dither()
    }

    /// The vertex and fragment entry points of this variant, for records
    /// drawn `flat` (none of them turned).
    fn entries(self, flat: bool) -> (&'static str, &'static str) {
        if self.solid()
            && flat
            && let Some(entries) = self.flat_entries()
        {
            return entries;
        }
        let fill = self.kind().map(u32::from) == Some(FRAGMENT_KIND_FILL);
        if self.draws_paths() {
            if self.rounded() || !self.solid() {
                ("vs_side", "fs_main")
            } else {
                ("vs_side_solid", "fs_solid")
            }
        } else if self.rounded() {
            ("vs_record", "fs_main")
        } else if self.solid() {
            ("vs_record_solid", "fs_solid")
        } else if fill && !self.ablation().material {
            ("vs_record_gradient_fill", "fs_gradient_fill")
        } else {
            ("vs_record", "fs_main")
        }
    }

    // The entry points that draw only solid records of one kind, none of them
    // turned, if this variant's kind has them.
    fn flat_entries(self) -> Option<(&'static str, &'static str)> {
        let dither = usize::from(self.dither());
        if self.draws_paths() {
            return Some(if self.rounded() {
                ("vs_side_rounded_slice", "fs_rounded_slice")
            } else {
                SLICE_ENTRIES[dither]
            });
        }
        match self.kind().map(u32::from) {
            Some(FRAGMENT_KIND_FILL) if self.clip() == SegmentClip::Untested => {
                Some(FLAT_FILL_ENTRIES[dither])
            }
            Some(FRAGMENT_KIND_FILL) if !self.dither() => {
                Some(("vs_record_rounded_fill", "fs_rounded_fill"))
            }
            Some(FRAGMENT_KIND_STROKE) if self.rounded() && !self.dither() => {
                Some(("vs_record_rounded_stroke", "fs_rounded_stroke"))
            }
            _ => None,
        }
    }

    fn general(self) -> Self {
        Self::GENERAL
            .with_kinds((ALL_SHAPE_KINDS & !LINE_KINDS) | (self.kinds() & LINE_KINDS))
            .with_ablation(self.ablation())
            .clipped_by(self.clip())
    }

    /// The general variant with every kind, lines and path slices too.
    fn universal(self) -> Self {
        Self::GENERAL
            .with_kinds(ALL_SHAPE_KINDS)
            .with_ablation(self.ablation())
            .clipped_by(self.clip())
    }

    /// The variant, keeping the rounded clip `clip` names: the general
    /// variant tests every rect clip, but no fallback may drop a rounding.
    const fn clipped_by(self, clip: SegmentClip) -> Self {
        if matches!(clip, SegmentClip::Rounded) {
            self.with_clip(clip)
        } else {
            self
        }
    }

    // Whether it draws path fills alone, each slice from the two sides around
    // it. The variants that draw them among other kinds read records.
    pub(crate) fn draws_paths(self) -> bool {
        self.kinds() == TRAPEZOID_KIND
    }

    // The kinds of shapes it draws, one bit each.
    #[inline]
    pub(crate) const fn kinds(self) -> u8 {
        self.0.to_le_bytes()[0]
    }

    fn rounded(self) -> bool {
        self.clip() == SegmentClip::Rounded
    }

    fn joined(self) -> Self {
        if self.solid() {
            Self(self.0 | VARIANT_DITHER_BIT)
        } else {
            Self(self.0 | VARIANT_INTERIOR_BIT)
        }
    }
}

/// How a segment's draw meets its placement's clip: a scissor or no clip
/// leaves the shader nothing to test, a rect clip off the scissor's grid is
/// tested per fragment, and a rounded clip gives every fragment coverage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum SegmentClip {
    Untested,
    Tested,
    Rounded,
}

impl SegmentClip {
    /// The clip a draw under `placement` tests, given whether its rect clip
    /// became the draw's scissor.
    pub(crate) fn of(placement: &crate::scene::Placement, scissored: bool) -> Self {
        if placement.clip_rounded() {
            Self::Rounded
        } else if placement.clip().is_some() && !scissored {
            Self::Tested
        } else {
            Self::Untested
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShapeVariants {
    Enabled,
    Disabled,
}

impl ShapeVariants {
    pub(crate) fn current() -> Self {
        if shape_variants_enabled() {
            Self::Enabled
        } else {
            Self::Disabled
        }
    }
}

fn shape_variants_enabled() -> bool {
    !cranpose_core::DIAGNOSTICS.shape_variants.equals("0")
}

/// How a pipeline meets its pass's depth buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShapeDepth {
    /// The pass has no depth buffer.
    Off,
    /// Paints what the opaque interiors of later records leave visible.
    Tested,
    /// Lays down opaque interiors, front to back, ahead of the paint.
    Interior,
}

impl ShapeDepth {
    #[inline]
    fn of(depth: PassDepth) -> Self {
        if depth.is_on() {
            Self::Tested
        } else {
            Self::Off
        }
    }

    pub(super) fn stencil_state(self) -> Option<wgpu::DepthStencilState> {
        let (depth_write_enabled, depth_compare) = match self {
            Self::Off => return None,
            Self::Tested => (false, wgpu::CompareFunction::Less),
            Self::Interior => (true, wgpu::CompareFunction::Less),
        };
        Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(depth_write_enabled),
            depth_compare: Some(depth_compare),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        })
    }
}

/// Which records a shape pipeline draws turned, as `SHAPE_TURNS` in the
/// shape shader: none, every one, or each as its placement says.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ShapeTurns {
    None,
    All,
    Mixed,
}

impl ShapeTurns {
    /// The turns of records placed under `turn`, in a pass whose flat and
    /// turned records alternate often when `mixed`.
    pub(crate) fn of(turn: SegmentTransform, mixed: bool) -> Self {
        if mixed {
            Self::Mixed
        } else if turn.is_identity() {
            Self::None
        } else {
            Self::All
        }
    }

    fn constant(self) -> f64 {
        match self {
            Self::None => 0.0,
            Self::All => 1.0,
            Self::Mixed => 2.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ShapePipelineKey {
    pub(crate) variant: ShapeVariant,
    pub(crate) blend_mode: BlendMode,
    pub(crate) tier: RunTier,
    pub(crate) turns: ShapeTurns,
    pub(crate) depth: ShapeDepth,
}

impl ShapePipelineKey {
    // The flat solid rect fill of a pass without a depth buffer, which every
    // screen draws, a launch's first frames included.
    pub(crate) const SOLID_RECT: Self = Self {
        variant: ShapeVariant::from_parts(ShapeVariantParts {
            kinds: 1 << FRAGMENT_KIND_FILL,
            brush: None,
            solid: true,
            clip: SegmentClip::Untested,
            interior: false,
            dither: false,
            ablation: ShapeAblation {
                material: false,
                fill: false,
            },
        }),
        blend_mode: BlendMode::SrcOver,
        tier: RunTier::Arena,
        turns: ShapeTurns::None,
        depth: ShapeDepth::Off,
    };

    pub(crate) fn may_draw_segment(&self, segment: &RecordSegment) -> bool {
        if supported_blend_mode(segment.blend) != self.blend_mode {
            return false;
        }
        if (variant_kinds(segment.kinds) & self.variant.kinds()) == 0 {
            return false;
        }
        if self.variant.solid() && segment.gradient {
            return false;
        }
        if !self.variant.solid() && !segment.gradient && !segment.vertex_gradient {
            return false;
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn general_for(blend_mode: BlendMode, tier: RunTier) -> Self {
        Self {
            blend_mode,
            tier,
            variant: ShapeVariant::GENERAL,
            turns: ShapeTurns::None,
            depth: ShapeDepth::Off,
        }
    }

    /// The pipeline that lays down the opaque interiors of this key's
    /// draws, if they have any: plain source-over draws, under a rounded
    /// clip within one of its bands. A turned record's layer draws in place
    /// only under a rigid turn, which keeps the interior's half-pixel inset
    /// exact. The interior shader reads only the tier and the turns, so
    /// every variant shares one pipeline per tier and turns: one compile,
    /// and draws of different variants lay their interiors down together.
    pub(crate) fn interior(self) -> Option<Self> {
        let ablation = self.variant.ablation();
        (self.depth == ShapeDepth::Tested
            && self.blend_mode == BlendMode::SrcOver
            && !ablation.material
            && !ablation.fill)
            .then_some(Self {
                variant: ShapeVariant::GENERAL,
                depth: ShapeDepth::Interior,
                ..self
            })
    }

    pub(crate) fn general(self) -> Self {
        Self {
            tier: RunTier::Either,
            variant: self.variant.general(),
            ..self
        }
    }

    /// The one pipeline that draws every key with this one's blend, depth
    /// and clip rounding: every kind, records turned or not, from either
    /// tier.
    pub(crate) fn universal(self) -> Self {
        Self {
            tier: RunTier::Either,
            variant: self.variant.universal(),
            turns: ShapeTurns::Mixed,
            ..self
        }
    }

    pub(crate) fn is_general(self) -> bool {
        self.variant == self.variant.general()
    }

    pub(crate) fn joined(self) -> Self {
        Self {
            variant: self.variant.joined(),
            ..self
        }
    }

    // The key of the pipeline that draws this one's records: the program of
    // rounded clips draws flat solid fills under a rect clip too, and on wasm
    // the dithered rounded path-slice program draws undithered ones too.
    pub(crate) fn drawn_with(self) -> Self {
        PackedShapeKey::unpack(PackedShapeKey::from(self).bits()).unwrap_or(self)
    }

    // Keys with a wider clip test whose shader draws this key's records with
    // identical pixels: `Untested` can draw through `Tested` or `Rounded`, and
    // `Tested` through `Rounded` (except `ShapeDepth::Interior`, which has no
    // rounded variant). Narrowest-first so `Tested` wins when both are built.
    pub(crate) fn clip_supersets(self) -> [Option<Self>; 2] {
        if self.depth == ShapeDepth::Interior {
            return [None, None];
        }
        let with_clip = |clip| {
            let mut variant = self.variant.with_clip(clip);
            if clip == SegmentClip::Rounded {
                variant = ShapeVariant(variant.0 & !VARIANT_INTERIOR_BIT);
            }
            Self { variant, ..self }
        };
        match self.variant.clip() {
            SegmentClip::Untested => [
                Some(with_clip(SegmentClip::Tested)),
                Some(with_clip(SegmentClip::Rounded)),
            ],
            SegmentClip::Tested => [Some(with_clip(SegmentClip::Rounded)), None],
            SegmentClip::Rounded => [None, None],
        }
    }

    pub(crate) fn program(self, mode: RunBufferMode) -> ShapeProgram {
        let Self {
            tier,
            variant,
            turns,
            depth,
            ..
        } = self;
        let kinds = variant.kinds();
        let ablation = variant.ablation();
        let draws_strokes = kinds & (1 << FRAGMENT_KIND_STROKE) != 0;
        let draws_arcs = kinds & (1 << FRAGMENT_KIND_ARC) != 0;
        let draws_segments = kinds & (1 << FRAGMENT_KIND_LINE) != 0;
        let draws_trapezoids = kinds & (1 << FRAGMENT_KIND_TRAPEZOID) != 0;
        let draws_lines = draws_segments || draws_trapezoids;
        let draws_bands = mode.storage && (draws_arcs || draws_strokes);
        let constants = [
            ("SHAPE_KIND_FIXED", variant.kind().map_or(-1.0, f64::from)),
            ("DRAWS_STROKES", f64::from(u8::from(draws_strokes))),
            ("DRAWS_ARCS", f64::from(u8::from(draws_arcs))),
            ("DRAWS_SEGMENTS", f64::from(u8::from(draws_segments))),
            ("DRAWS_TRAPEZOIDS", f64::from(u8::from(draws_trapezoids))),
            ("DRAWS_LINES", f64::from(u8::from(draws_lines))),
            ("DRAWS_BANDS", f64::from(u8::from(draws_bands))),
            ("BRUSH_KIND_FIXED", variant.brush().map_or(-1.0, f64::from)),
            ("SHAPE_SOLID", f64::from(u8::from(variant.solid()))),
            (
                "SHAPE_CLIPPED",
                f64::from(u8::from(variant.clip() != SegmentClip::Untested)),
            ),
            ("SHAPE_ROUNDED_CLIP", f64::from(u8::from(variant.rounded()))),
            (
                "SHAPE_INTERIOR",
                f64::from(u8::from(variant.interior() && !variant.rounded())),
            ),
            ("SHAPE_DITHER", f64::from(u8::from(variant.dither()))),
            ("SHAPE_TURNS", turns.constant()),
            ("SHAPE_TIER", f64::from(tier as u8)),
            ("SHAPE_BANDS", f64::from(u8::from(mode.storage))),
            (
                "SHAPE_TRIG_FILLED",
                f64::from(u8::from(mode.trig_fill.is_some())),
            ),
            ("SHAPE_FLAT", f64::from(u8::from(ablation.material))),
            ("SHAPE_DISCARD", f64::from(u8::from(ablation.fill))),
        ];
        let (vertex_entry, fragment_entry) = if depth == ShapeDepth::Interior {
            ("vs_record_interior", "fs_interior")
        } else {
            variant.entries(turns == ShapeTurns::None)
        };
        ShapeProgram {
            vertex_entry,
            fragment_entry,
            constants,
        }
    }

    // The pipeline that one solid fill draws with. No placement and no size
    // changes it: they tell between gradients alone.
    #[inline]
    pub(crate) fn of_solid_fill(
        ablation: ShapeAblation,
        turns: ShapeTurns,
        (depth, clip): (PassDepth, SegmentClip),
    ) -> Self {
        Self::of_solid_fill_in(ablation, ShapeVariants::current(), turns, (depth, clip))
    }

    #[inline]
    pub(crate) fn of_solid_fill_in(
        ablation: ShapeAblation,
        variants: ShapeVariants,
        turns: ShapeTurns,
        (depth, clip): (PassDepth, SegmentClip),
    ) -> Self {
        let base = match variants {
            ShapeVariants::Enabled => Self::SOLID_RECT.variant.with_clip(clip),
            ShapeVariants::Disabled => ShapeVariant::GENERAL.clipped_by(clip),
        };
        Self {
            variant: base.with_ablation(ablation),
            turns,
            depth: ShapeDepth::of(depth),
            ..Self::SOLID_RECT
        }
    }

    // The pipeline `segment` of a run at `placement` draws with.
    pub(crate) fn of_run(
        segment: &RecordSegment,
        placement: &crate::scene::Placement,
        tier: RunTier,
        ablation: ShapeAblation,
        turns: ShapeTurns,
        (depth, clip): (PassDepth, SegmentClip),
        snap: ViewportSnap,
    ) -> Self {
        let blend_mode = supported_blend_mode(segment.blend);
        let laid = depth.is_on()
            && blend_mode == BlendMode::SrcOver
            && !placement.paints()
            && clip != SegmentClip::Rounded
            && !ablation.material
            && !ablation.fill;
        Self {
            blend_mode,
            tier,
            variant: ShapeVariant::of_segment(
                segment,
                clip,
                ablation,
                laid,
                (
                    turns == ShapeTurns::None,
                    turns == ShapeTurns::None
                        && placement.snap_anchor().is_some()
                        && snap == ViewportSnap::Whole,
                ),
            ),
            turns,
            depth: ShapeDepth::of(depth),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ViewportSnap {
    Whole,
    Fractional,
}

impl ViewportSnap {
    pub(crate) fn of(offset: [f32; 2]) -> Self {
        if offset.iter().all(|&value| whole::is_whole(value)) {
            Self::Whole
        } else {
            Self::Fractional
        }
    }
}

/// The entry points and pipeline constants of the shape program a key names.
pub(crate) struct ShapeProgram {
    pub(crate) vertex_entry: &'static str,
    pub(crate) fragment_entry: &'static str,
    pub(crate) constants: [(&'static str, f64); 19],
}

const GENERAL_VERTEX_CONSTANTS: &[&str] = &[
    "DRAWS_ARCS",
    "DRAWS_BANDS",
    "DRAWS_LINES",
    "DRAWS_SEGMENTS",
    "DRAWS_STROKES",
    "DRAWS_TRAPEZOIDS",
    "SHAPE_CLIPPED",
    "SHAPE_DITHER",
    "SHAPE_INTERIOR",
    "SHAPE_ROUNDED_CLIP",
    "SHAPE_SOLID",
    "SHAPE_TIER",
    "SHAPE_TRIG_FILLED",
    "SHAPE_TURNS",
];

const SLICE_VERTEX_CONSTANTS: &[&str] = &["SHAPE_CLIPPED", "SHAPE_TIER", "SHAPE_TURNS"];

const GRADIENT_SLICE_VERTEX_CONSTANTS: &[&str] =
    &["SHAPE_CLIPPED", "SHAPE_DITHER", "SHAPE_TIER", "SHAPE_TURNS"];

const INTERIOR_VERTEX_CONSTANTS: &[&str] = &[
    "DRAWS_ARCS",
    "DRAWS_BANDS",
    "DRAWS_LINES",
    "DRAWS_STROKES",
    "SHAPE_TIER",
    "SHAPE_TRIG_FILLED",
    "SHAPE_TURNS",
];

const GENERAL_FRAGMENT_CONSTANTS: &[&str] = &[
    "BRUSH_KIND_FIXED",
    "DRAWS_ARCS",
    "DRAWS_LINES",
    "DRAWS_SEGMENTS",
    "DRAWS_STROKES",
    "DRAWS_TRAPEZOIDS",
    "SHAPE_BANDS",
    "SHAPE_CLIPPED",
    "SHAPE_DISCARD",
    "SHAPE_DITHER",
    "SHAPE_FLAT",
    "SHAPE_INTERIOR",
    "SHAPE_KIND_FIXED",
    "SHAPE_ROUNDED_CLIP",
    "SHAPE_SOLID",
    "SHAPE_TURNS",
];

const SLICE_FRAGMENT_CONSTANTS: &[&str] = &["SHAPE_CLIPPED", "SHAPE_DISCARD", "SHAPE_FLAT"];

const ROUNDED_SLICE_FRAGMENT_CONSTANTS: &[&str] = &[
    "SHAPE_CLIPPED",
    "SHAPE_DISCARD",
    "SHAPE_DITHER",
    "SHAPE_FLAT",
];

// Keeps only override constants reachable from `entry` so WebGPU backends such
// as Safari do not reject a stage for receiving another stage's overrides.
pub(crate) fn stage_constants<'a>(
    entry: &str,
    constants: &[(&'a str, f64)],
) -> smallvec::SmallVec<[(&'a str, f64); 19]> {
    if constants.is_empty() {
        return smallvec::SmallVec::new();
    }
    let used: &[&str] = match entry {
        "vs_record"
        | "vs_record_solid"
        | "vs_record_plain_fill"
        | "vs_record_rounded_fill"
        | "vs_record_rounded_stroke"
        | "vs_record_dithered_fill"
        | "vs_record_gradient_fill"
        | "vs_side"
        | "vs_side_solid" => GENERAL_VERTEX_CONSTANTS,
        "vs_side_slice" => SLICE_VERTEX_CONSTANTS,
        "vs_side_gradient_slice" | "vs_side_rounded_slice" => GRADIENT_SLICE_VERTEX_CONSTANTS,
        "vs_record_interior" => INTERIOR_VERTEX_CONSTANTS,
        "fs_main" | "fs_solid" | "fs_plain_fill" | "fs_rounded_fill" | "fs_rounded_stroke"
        | "fs_dithered_fill" | "fs_gradient_fill" => GENERAL_FRAGMENT_CONSTANTS,
        "fs_slice" | "fs_gradient_slice" => SLICE_FRAGMENT_CONSTANTS,
        "fs_rounded_slice" => ROUNDED_SLICE_FRAGMENT_CONSTANTS,
        "fs_interior" => &[],
        _ => return smallvec::SmallVec::from_slice(constants),
    };
    constants
        .iter()
        .copied()
        .filter(|(name, _)| used.contains(name))
        .collect()
}

pub(crate) fn create_shape_pipeline(
    device: &wgpu::Device,
    cache: Option<&wgpu::PipelineCache>,
    surface_format: wgpu::TextureFormat,
    shader: &SharedShader,
    key: ShapePipelineKey,
    mode: RunBufferMode,
) -> wgpu::RenderPipeline {
    let ShapePipelineKey {
        blend_mode,
        tier,
        variant,
        turns,
        depth,
    } = key;
    let ShapeProgram {
        vertex_entry,
        fragment_entry,
        constants,
    } = key.program(mode);
    let blend = (depth != ShapeDepth::Interior).then(|| blend_state_for_mode(blend_mode));
    let layouts = if depth != ShapeDepth::Interior && variant.draws_paths() {
        side_vertex_layouts()
    } else {
        record_vertex_layouts()
    };
    let instance_layout = layouts.map(Some);
    let vertex_constants = stage_constants(vertex_entry, &constants);
    let fragment_constants = stage_constants(fragment_entry, &constants);
    let stages = shader.stages_split(
        (vertex_entry, &vertex_constants),
        (fragment_entry, &fragment_constants),
        &constants,
    );

    create_render_pipeline_logged(
        device,
        cache,
        format_args!(
            "shape blend={blend_mode:?} tier={tier:?} variant={variant:?} turns={turns:?} depth={depth:?}"
        ),
        wgpu::RenderPipelineDescriptor {
            label: Some("Shape Pipeline"),
            layout: Some(shader.layout()),
            vertex: wgpu::VertexState {
                module: &stages.vertex,
                entry_point: Some(stages.vertex_entry.as_ref()),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: stages.vertex_constants,
                    ..wgpu::PipelineCompilationOptions::default()
                },
                buffers: &instance_layout,
            },
            fragment: Some(wgpu::FragmentState {
                module: &stages.fragment,
                entry_point: Some(stages.fragment_entry.as_ref()),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: stages.constants,
                    ..wgpu::PipelineCompilationOptions::default()
                },
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: depth.stencil_state(),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        },
    )
}

#[cfg(test)]
#[path = "tests/shape_variant_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/stage_override_constants_tests.rs"]
mod stage_override_constants_tests;
