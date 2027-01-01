use std::{ops::Range, rc::Rc};

use cranpose_core::NodeId;
use cranpose_ui::{
    GraphicsLayer, ModifierNodeSlices, Rect, TextOverflow,
    text::{RenderString, SharedTextStyle},
};
pub use cranpose_ui_graphics::transform::{FrontPolygon, ProjectiveTransform, quad_bounds};
use cranpose_ui_graphics::{CommandRecording, DrawPlacement, DrawPrimitive, RecordingSummary};

use crate::{
    glyph_reach::{glyph_bounds, outline_bounds},
    text_paint::{TextPaint, TextPaintCache},
};

#[cfg(feature = "layer-tree")]
mod inline_node;
#[cfg(feature = "layer-tree")]
mod layer_node;
#[cfg(feature = "layer-tree")]
mod layer_properties;
#[cfg(feature = "layer-tree")]
pub use inline_node::InlineNode;
#[cfg(feature = "layer-tree")]
pub use layer_node::{LayerNode, PrimitiveEntry, RenderNode, for_each_in_draw_order};
#[cfg(feature = "layer-tree")]
pub use layer_properties::LayerProperties;

/// Reasons a layer is drawn into its own offscreen buffer instead of directly into its parent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IsolationReasons {
    /// The layer asked for offscreen compositing.
    pub explicit_offscreen: bool,
    /// The layer clips to a shape that is not a rectangle.
    pub shape_clip: bool,
    /// The layer applies a render effect to its content.
    pub effect: bool,
    /// The layer applies an effect to what lies behind it.
    pub backdrop: bool,
    /// The layer's alpha is below one and must apply to its content as a group.
    pub group_opacity: bool,
    /// The layer uses a blend mode other than source-over.
    pub blend_mode: bool,
}

impl IsolationReasons {
    /// Whether at least one reason requires the layer to be isolated.
    pub fn has_any(self) -> bool {
        self.explicit_offscreen
            || self.shape_clip
            || self.effect
            || self.backdrop
            || self.group_opacity
            || self.blend_mode
    }
}

// Whether graphics layers `a` and `b` read alike, `None` reading as the
// default.
#[inline]
pub(crate) fn graphics_layers_read_alike(
    a: Option<&GraphicsLayer>,
    b: Option<&GraphicsLayer>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (a, b) => a.unwrap_or(&GraphicsLayer::DEFAULT) == b.unwrap_or(&GraphicsLayer::DEFAULT),
    }
}

/// Whether a renderer may keep the rasterized pixels of a layer between frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CachePolicy {
    /// The layer is drawn directly each frame.
    #[default]
    None,
    /// The layer is a candidate for a raster cache because it is isolated, scaled or rotated.
    Auto,
    /// The app draws the layer offscreen (`CompositingStrategy::Offscreen`):
    /// a layer that its render effect's shader alone draws keeps that
    /// output from its first frame, and draws it again only when it changes.
    Offscreen,
}

impl CachePolicy {
    /// Whether a renderer may keep the layer's pixels between frames.
    pub fn keeps_pixels(self) -> bool {
        self != Self::None
    }
}

/// Pointer handling attached to a layer.
#[derive(Clone)]
pub struct HitTestNode {
    /// The node's modifier slices, shared rather than copied: they hold its
    /// pointer inputs and the pointer icon it asks for while hovered. A node
    /// that only names an icon is still a hit target, which is how a
    /// decorative panel carries a cursor without handling clicks.
    pub handlers: Rc<ModifierNodeSlices>,
}

/// One draw primitive together with its clip.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawPrimitiveNode {
    /// The shape, image or other primitive to draw.
    pub primitive: DrawPrimitive,
    /// Rectangle that cuts the primitive, or `None` when it is not clipped.
    pub clip: Option<Rect>,
}

const TEXT_RECT_KIND_SHIFT: u32 = 25;
const TEXT_OVERFLOW_SHIFT: u32 = 27;
const TEXT_CLIP_KIND_SHIFT: u32 = 30;
const TEXT_NODE_ID_MASK: u32 = (1 << 25) - 1;
const TEXT_RECT_KIND_MASK: u32 = 0b11 << TEXT_RECT_KIND_SHIFT;
const TEXT_OVERFLOW_MASK: u32 = 0b111 << TEXT_OVERFLOW_SHIFT;
const TEXT_CLIP_KIND_MASK: u32 = 0b11 << TEXT_CLIP_KIND_SHIFT;
const TEXT_NODE_ID_IN_RARE: u32 = TEXT_NODE_ID_MASK;

const TEXT_RECT_ORIGIN: u32 = 0;
const TEXT_RECT_INLINE_XY: u32 = 1;
const TEXT_RECT_RARE: u32 = 2;

const TEXT_OVERFLOW_CLIP: u32 = 0;
const TEXT_OVERFLOW_ELLIPSIS: u32 = 1;
const TEXT_OVERFLOW_VISIBLE: u32 = 2;
const TEXT_OVERFLOW_START_ELLIPSIS: u32 = 3;
const TEXT_OVERFLOW_MIDDLE_ELLIPSIS: u32 = 4;
const TEXT_OVERFLOW_SCALE_DOWN: u32 = 5;

const TEXT_CLIP_NONE: u32 = 0;
const TEXT_CLIP_PADDED_WH: u32 = 1;
const TEXT_CLIP_ALIGNED_WH: u32 = 2;
const TEXT_CLIP_RARE: u32 = 3;

const TEXT_CLIP_PAD_PX: f32 = 1.0;
const CLIP_Q16_SCALE: f32 = 16.0;
const CLIP_Q16_INV_SCALE: f32 = 1.0 / CLIP_Q16_SCALE;
const TEXT_XY_SCALE: f32 = 80.0;

#[derive(Clone, Debug, PartialEq)]
struct TextPrimitiveRare {
    clip: Option<Rect>,
    custom_rect: Option<Rect>,
    scale_down_min_sp: f32,
    overflow_node_id: Option<NodeId>,
    custom_font_size: Option<f32>,
}

fn encode_overflow(overflow: TextOverflow) -> (u32, f32) {
    match overflow {
        TextOverflow::Clip => (TEXT_OVERFLOW_CLIP, 0.0),
        TextOverflow::Ellipsis => (TEXT_OVERFLOW_ELLIPSIS, 0.0),
        TextOverflow::Visible => (TEXT_OVERFLOW_VISIBLE, 0.0),
        TextOverflow::StartEllipsis => (TEXT_OVERFLOW_START_ELLIPSIS, 0.0),
        TextOverflow::MiddleEllipsis => (TEXT_OVERFLOW_MIDDLE_ELLIPSIS, 0.0),
        TextOverflow::ScaleDown { min_font_size_sp } => {
            (TEXT_OVERFLOW_SCALE_DOWN, min_font_size_sp)
        }
    }
}

fn encode_node_id(node_id: NodeId) -> (u32, Option<NodeId>) {
    match u32::try_from(node_id.0) {
        Ok(id) if id < TEXT_NODE_ID_IN_RARE => (id, None),
        _ => (TEXT_NODE_ID_IN_RARE, Some(node_id)),
    }
}

#[inline]
fn encode_u16_scaled(value: f32, scale: f32) -> Option<u16> {
    if value.to_bits() == 0 {
        return Some(0);
    }
    if !value.is_finite() || value < 0.0 || value.to_bits() == (-0.0_f32).to_bits() {
        return None;
    }
    let scaled = value * scale + 0.5;
    if scaled >= f32::from(u16::MAX) + 1.0 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "scaled is bounds-checked to 0..=u16::MAX and round-tripped bit-for-bit"
    )]
    let q = scaled as u16;
    ((f32::from(q) / scale).to_bits() == value.to_bits()).then_some(q)
}

#[inline]
fn encode_clip(rect: Rect, clip: Option<Rect>) -> (u32, [u16; 2], Option<Rect>) {
    let Some(clip) = clip else {
        return (TEXT_CLIP_NONE, [0, 0], None);
    };
    if let (Some(w), Some(h)) = (
        encode_u16_scaled(clip.width, CLIP_Q16_SCALE),
        encode_u16_scaled(clip.height, CLIP_Q16_SCALE),
    ) {
        if (rect.x - TEXT_CLIP_PAD_PX).to_bits() == clip.x.to_bits()
            && (rect.y - TEXT_CLIP_PAD_PX).to_bits() == clip.y.to_bits()
        {
            return (TEXT_CLIP_PADDED_WH, [w, h], None);
        }
        if rect.x.to_bits() == clip.x.to_bits() && rect.y.to_bits() == clip.y.to_bits() {
            return (TEXT_CLIP_ALIGNED_WH, [w, h], None);
        }
    }
    (TEXT_CLIP_RARE, [0, 0], Some(clip))
}

#[inline]
fn encode_rect_and_clip(
    rect: Rect,
    layout: &cranpose_text::TextLayout,
    clip: Option<Rect>,
) -> (u32, u32, [u16; 2], Option<Rect>, Option<Rect>) {
    let (clip_kind, clip_wh_q16, rare_clip) = encode_clip(rect, clip);
    if rect.width.to_bits() == layout.width().to_bits()
        && rect.height.to_bits() == layout.height().to_bits()
    {
        if (rect.x.to_bits() | rect.y.to_bits()) == 0 {
            return (TEXT_RECT_ORIGIN, clip_kind, clip_wh_q16, None, rare_clip);
        }
        if clip_kind == TEXT_CLIP_NONE
            && let (Some(x), Some(y)) = (
                encode_u16_scaled(rect.x, TEXT_XY_SCALE),
                encode_u16_scaled(rect.y, TEXT_XY_SCALE),
            )
        {
            return (TEXT_RECT_INLINE_XY, TEXT_CLIP_NONE, [x, y], None, None);
        }
    }
    (
        TEXT_RECT_RARE,
        clip_kind,
        clip_wh_q16,
        Some(rect),
        rare_clip,
    )
}

/// Description of a [`TextPrimitiveNode`] to construct.
#[derive(Clone, Debug)]
pub struct TextPrimitiveSpec {
    /// Layout node that owns the text.
    pub node_id: NodeId,
    /// Box of the laid-out text in logical pixels, after alignment and panning.
    pub rect: Rect,
    /// The string and its spans, as the renderer's draws carry them across
    /// threads, shared with the prepared layout it came from so no frame
    /// converts or copies it.
    pub render_text: std::sync::Arc<RenderString>,
    /// The lines and glyphs the text draws, from its top left corner at
    /// `rect`'s.
    pub layout: cranpose_text::TextLayout,
    /// Shared so every frame's draws of this text hand over the same style
    /// instead of copying it.
    pub text_style: SharedTextStyle,
    /// Resolved font size in logical pixels.
    pub font_size: f32,
    /// How the text was laid out to handle text that does not fit.
    pub overflow: TextOverflow,
    /// Rectangle that cuts the glyphs: the node's box when the layout overflows it and overflow
    /// is not visible, or when the text pans; `None` otherwise, as Compose cuts a text.
    pub clip: Option<Rect>,
    /// What a renderer reads of `text_style` and `render_text`'s spans to draw the
    /// glyphs, so that drawing a plain text does not load the style.
    pub paint: TextPaintCache,
}

/// A run of text to draw, with the layout facts that a renderer needs.
#[derive(Clone, Debug, PartialEq)]
pub struct TextPrimitiveNode {
    /// The string and its spans, as the renderer's draws carry them across
    /// threads, shared with the prepared layout it came from so no frame
    /// converts or copies it.
    pub render_text: std::sync::Arc<RenderString>,
    // The lines and glyphs the text draws, from its top left corner at
    // `rect`'s. Private so callers update it together with `rect` and `clip`.
    layout: cranpose_text::TextLayout,
    /// Shared so every frame's draws of this text hand over the same style
    /// instead of copying it.
    pub text_style: SharedTextStyle,
    /// What a renderer reads of `text_style` and `render_text`'s spans to draw the
    /// glyphs, so that drawing a plain text does not load the style.
    pub paint: TextPaintCache,
    // Rare overflow state (panned/custom rect, panned/non-Q16 clip, ScaleDown
    // min size, >= 2^25-1 node id, or custom font size diverging from
    // `text_style`): None for standard unpanned texts.
    rare: Option<Box<TextPrimitiveRare>>,
    // Inline scaled pair: `[x, y]` in 1/80 px when `TEXT_RECT_INLINE_XY`
    // (unclipped padded text), or clip `[w, h]` in 1/16 px when clipped.
    xy_or_clip_wh: [u16; 2],
    // Bits 0..=24: `NodeId` (`TEXT_NODE_ID_IN_RARE` spills to `rare`).
    // Bits 25..=26: `TEXT_RECT_*` tag.
    // Bits 27..=29: `TEXT_OVERFLOW_*` tag.
    // Bits 30..=31: `TEXT_CLIP_*` tag.
    node_id_and_tags: u32,
}

const _: () = assert!(
    size_of::<TextPrimitiveNode>() <= 64,
    "TextPrimitiveNode stays at most 64 B"
);
const _: () = assert!(
    size_of::<Option<TextPrimitiveNode>>() <= 64,
    "Option<TextPrimitiveNode> stays niche-packed at 64 B"
);

impl From<TextPrimitiveSpec> for TextPrimitiveNode {
    fn from(spec: TextPrimitiveSpec) -> Self {
        Self::new(spec)
    }
}

impl TextPrimitiveNode {
    /// Constructs a text primitive from `spec`.
    pub fn new(spec: TextPrimitiveSpec) -> Self {
        let (overflow_tag, scale_down_min_sp) = encode_overflow(spec.overflow);
        let (packed_node_id, overflow_node_id) = encode_node_id(spec.node_id);
        let (rect_kind, clip_kind, xy_or_clip_wh, custom_rect, rare_clip) =
            encode_rect_and_clip(spec.rect, &spec.layout, spec.clip);
        let custom_font_size = if spec
            .paint
            .cached()
            .is_some_and(|paint| paint.font_size.to_bits() == spec.font_size.to_bits())
        {
            None
        } else {
            let style_font_size = spec
                .text_style
                .resolve_font_size(cranpose_ui_graphics::DEFAULT_FONT_SIZE);
            (spec.font_size.to_bits() != style_font_size.to_bits()).then_some(spec.font_size)
        };
        let rare = (rare_clip.is_some()
            || custom_rect.is_some()
            || overflow_tag == TEXT_OVERFLOW_SCALE_DOWN
            || overflow_node_id.is_some()
            || custom_font_size.is_some())
        .then(|| {
            Box::new(TextPrimitiveRare {
                clip: rare_clip,
                custom_rect,
                scale_down_min_sp,
                overflow_node_id,
                custom_font_size,
            })
        });
        Self {
            render_text: spec.render_text,
            layout: spec.layout,
            text_style: spec.text_style,
            paint: spec.paint,
            rare,
            xy_or_clip_wh,
            node_id_and_tags: packed_node_id
                | (rect_kind << TEXT_RECT_KIND_SHIFT)
                | (overflow_tag << TEXT_OVERFLOW_SHIFT)
                | (clip_kind << TEXT_CLIP_KIND_SHIFT),
        }
    }

    /// Box of the laid-out text in logical pixels, after alignment and panning.
    #[inline]
    pub fn rect(&self) -> Rect {
        match (self.node_id_and_tags & TEXT_RECT_KIND_MASK) >> TEXT_RECT_KIND_SHIFT {
            TEXT_RECT_ORIGIN => Rect {
                x: 0.0,
                y: 0.0,
                width: self.layout.width(),
                height: self.layout.height(),
            },
            TEXT_RECT_INLINE_XY => Rect {
                x: f32::from(self.xy_or_clip_wh[0]) / TEXT_XY_SCALE,
                y: f32::from(self.xy_or_clip_wh[1]) / TEXT_XY_SCALE,
                width: self.layout.width(),
                height: self.layout.height(),
            },
            _ => self.custom_rect(),
        }
    }

    #[cold]
    #[inline(never)]
    fn custom_rect(&self) -> Rect {
        self.rare
            .as_deref()
            .and_then(|rare| rare.custom_rect)
            .unwrap_or_else(|| Rect {
                x: 0.0,
                y: 0.0,
                width: self.layout.width(),
                height: self.layout.height(),
            })
    }

    /// The lines and glyphs the text draws, from its top left corner at
    /// [`Self::rect`]'s.
    #[inline]
    pub fn layout(&self) -> &cranpose_text::TextLayout {
        &self.layout
    }

    /// Updates the text layout, laid-out box and clip rectangle together so
    /// the packed box encoding always matches the layout's dimensions.
    pub fn set_layout_rect_and_clip(
        &mut self,
        layout: cranpose_text::TextLayout,
        rect: Rect,
        clip: Option<Rect>,
    ) {
        self.layout = layout;
        self.set_rect_and_clip(rect, clip);
    }

    /// Updates the box of the laid-out text while preserving any existing clip.
    pub fn set_rect(&mut self, rect: Rect) {
        let clip = self.clip();
        self.set_rect_and_clip(rect, clip);
    }

    /// Updates both the laid-out text box and clip rectangle in one pass.
    pub fn set_rect_and_clip(&mut self, rect: Rect, clip: Option<Rect>) {
        let (rect_kind, clip_kind, xy_or_clip_wh, custom_rect, rare_clip) =
            encode_rect_and_clip(rect, &self.layout, clip);
        self.xy_or_clip_wh = xy_or_clip_wh;
        self.node_id_and_tags = (self.node_id_and_tags
            & !(TEXT_RECT_KIND_MASK | TEXT_CLIP_KIND_MASK))
            | (rect_kind << TEXT_RECT_KIND_SHIFT)
            | (clip_kind << TEXT_CLIP_KIND_SHIFT);
        if let Some(rare) = self.rare.as_deref_mut() {
            rare.custom_rect = custom_rect;
            rare.clip = rare_clip;
            self.prune_rare_if_empty();
        } else if custom_rect.is_some() || rare_clip.is_some() {
            self.rare = Some(Box::new(TextPrimitiveRare {
                clip: rare_clip,
                custom_rect,
                scale_down_min_sp: 0.0,
                overflow_node_id: None,
                custom_font_size: None,
            }));
        }
    }

    /// Layout node that owns the text.
    #[inline]
    pub fn node_id(&self) -> NodeId {
        let raw = self.node_id_and_tags & TEXT_NODE_ID_MASK;
        if raw == TEXT_NODE_ID_IN_RARE {
            self.rare
                .as_deref()
                .and_then(|rare| rare.overflow_node_id)
                .unwrap_or(NodeId(raw as usize))
        } else {
            NodeId(raw as usize)
        }
    }

    /// Resolved font size in logical pixels.
    #[inline]
    pub fn font_size(&self) -> f32 {
        if let Some(paint) = self.paint.cached() {
            return paint.font_size;
        }
        if let Some(custom) = self.rare.as_deref().and_then(|rare| rare.custom_font_size) {
            return custom;
        }
        self.text_style
            .resolve_font_size(cranpose_ui_graphics::DEFAULT_FONT_SIZE)
    }

    /// How the text was laid out to handle text that does not fit.
    #[inline]
    pub fn overflow(&self) -> TextOverflow {
        match (self.node_id_and_tags & TEXT_OVERFLOW_MASK) >> TEXT_OVERFLOW_SHIFT {
            TEXT_OVERFLOW_CLIP => TextOverflow::Clip,
            TEXT_OVERFLOW_ELLIPSIS => TextOverflow::Ellipsis,
            TEXT_OVERFLOW_VISIBLE => TextOverflow::Visible,
            TEXT_OVERFLOW_START_ELLIPSIS => TextOverflow::StartEllipsis,
            TEXT_OVERFLOW_MIDDLE_ELLIPSIS => TextOverflow::MiddleEllipsis,
            _ => TextOverflow::ScaleDown {
                min_font_size_sp: self
                    .rare
                    .as_deref()
                    .map_or(0.0, |rare| rare.scale_down_min_sp),
            },
        }
    }

    /// Rectangle that cuts the glyphs, or `None` when the text is not clipped.
    #[inline]
    pub fn clip(&self) -> Option<Rect> {
        match (self.node_id_and_tags & TEXT_CLIP_KIND_MASK) >> TEXT_CLIP_KIND_SHIFT {
            TEXT_CLIP_NONE => None,
            TEXT_CLIP_PADDED_WH => {
                let rect = self.rect();
                Some(Rect {
                    x: rect.x - TEXT_CLIP_PAD_PX,
                    y: rect.y - TEXT_CLIP_PAD_PX,
                    width: f32::from(self.xy_or_clip_wh[0]) * CLIP_Q16_INV_SCALE,
                    height: f32::from(self.xy_or_clip_wh[1]) * CLIP_Q16_INV_SCALE,
                })
            }
            TEXT_CLIP_ALIGNED_WH => {
                let rect = self.rect();
                Some(Rect {
                    x: rect.x,
                    y: rect.y,
                    width: f32::from(self.xy_or_clip_wh[0]) * CLIP_Q16_INV_SCALE,
                    height: f32::from(self.xy_or_clip_wh[1]) * CLIP_Q16_INV_SCALE,
                })
            }
            _ => self.rare.as_deref().and_then(|rare| rare.clip),
        }
    }

    /// Updates the rectangle that cuts the glyphs.
    pub fn set_clip(&mut self, clip: Option<Rect>) {
        self.set_rect_and_clip(self.rect(), clip);
    }

    /// Updates the layout node id that owns the text primitive.
    pub fn set_node_id(&mut self, node_id: NodeId) {
        let (packed_node_id, overflow_node_id) = encode_node_id(node_id);
        self.node_id_and_tags = (self.node_id_and_tags & !TEXT_NODE_ID_MASK) | packed_node_id;
        if let Some(rare) = self.rare.as_deref_mut() {
            rare.overflow_node_id = overflow_node_id;
            self.prune_rare_if_empty();
        } else if overflow_node_id.is_some() {
            self.rare = Some(Box::new(TextPrimitiveRare {
                clip: None,
                custom_rect: None,
                scale_down_min_sp: 0.0,
                overflow_node_id,
                custom_font_size: None,
            }));
        }
    }

    /// Updates the overflow mode recorded on the text primitive.
    pub fn set_overflow(&mut self, overflow: TextOverflow) {
        let (overflow_tag, scale_down_min_sp) = encode_overflow(overflow);
        self.node_id_and_tags =
            (self.node_id_and_tags & !TEXT_OVERFLOW_MASK) | (overflow_tag << TEXT_OVERFLOW_SHIFT);
        if let Some(rare) = self.rare.as_deref_mut() {
            rare.scale_down_min_sp = scale_down_min_sp;
            self.prune_rare_if_empty();
        } else if overflow_tag == TEXT_OVERFLOW_SCALE_DOWN {
            self.rare = Some(Box::new(TextPrimitiveRare {
                clip: None,
                custom_rect: None,
                scale_down_min_sp,
                overflow_node_id: None,
                custom_font_size: None,
            }));
        }
    }

    fn prune_rare_if_empty(&mut self) {
        let keep = self.rare.as_deref().is_some_and(|rare| {
            rare.clip.is_some()
                || rare.custom_rect.is_some()
                || ((self.node_id_and_tags & TEXT_OVERFLOW_MASK) >> TEXT_OVERFLOW_SHIFT)
                    == TEXT_OVERFLOW_SCALE_DOWN
                || rare.overflow_node_id.is_some()
                || rare.custom_font_size.is_some()
        });
        if !keep {
            self.rare = None;
        }
    }

    /// The paint of the node's glyphs.
    pub fn paint(&self) -> &TextPaint {
        self.paint.get_or(|| {
            TextPaint::of(
                &self.text_style,
                self.render_text.span_styles(),
                (self.font_size(), &self.layout),
            )
        })
    }

    /// Conservative bounds for the emitted glyphs and paint: the clip, or
    /// the layout rectangle and wherever the ink of a glyph, a stroke's
    /// included, reaches past it. Returns `None` when an unclipped layout or
    /// style can draw beyond both: a visible overflow, a shadow of the style
    /// or a span, or a baseline shift.
    pub fn draw_bounds(&self) -> Option<Rect> {
        if let Some(clip) = self.clip() {
            return Some(clip);
        }
        if matches!(self.overflow(), TextOverflow::Visible) {
            return None;
        }
        // The paint, kept in the node, tells this without loading the style.
        let paint = self.paint();
        (!paint.casts_shadow && paint.baseline_shift == 0.0)
            .then(|| glyph_bounds(self.rect(), &self.layout, paint.spread))
    }

    /// Bounds for the glyphs of a text that draws nothing else, within
    /// [`Self::draw_bounds`]: the box around their outlines, spread by
    /// their paint, as the layout finds it at the first call
    /// ([`cranpose_text::TextLayout::outline_box`]). A glyph rounds its
    /// origin to a whole device pixel and covers the pixels its outline's
    /// edge crosses, so a renderer that tests pixels against these bounds
    /// grows them by two device pixels. Returns `None` where
    /// [`Self::draw_bounds`] does, for a text that draws a background or a
    /// decoration, for a layout without an outline box, and for glyphs the
    /// clip cuts whole.
    pub fn ink_bounds(&self) -> Option<Rect> {
        let bounds = self.draw_bounds()?;
        let paint = self.paint();
        if !paint.glyphs_only {
            return None;
        }
        outline_bounds(self.rect(), &self.layout, paint.spread)?.intersect(bounds)
    }

    #[cfg(feature = "window-damage")]
    pub(crate) fn draws_within(&self, bounds: Rect) -> bool {
        self.draw_bounds()
            .is_some_and(|drawn| rect_within(drawn, bounds))
    }
}

/// Whether a primitive draws before or after the children of its layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimitivePhase {
    /// Drawn under the children, like a background.
    BeforeChildren,
    /// Drawn over the children, like a foreground or overlay.
    AfterChildren,
}

/// A draw or a text that a layer draws.
#[derive(Clone, Debug, PartialEq)]
pub enum PrimitiveNode {
    /// A draw primitive with its clip.
    Draw(Box<DrawPrimitiveNode>),
    /// A text run.
    Text(Box<TextPrimitiveNode>),
}

/// How far past its bounds a layer that draws within them may still put
/// pixels: glyph and edge antialiasing.
pub const CONTAINED_DRAW_SLACK: f32 = 1.0;

/// Stable identity of one placement of a draw command: its layout node,
/// command index and placement pass. A `WithContent` command shares one CPU
/// recording between its two runs, while each placement retains independent
/// renderer state under this identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DrawCommandId {
    /// Layout node that owns the draw command.
    pub node_id: NodeId,
    /// Index of the command among the draw commands of the node.
    pub command_index: u32,
    /// Whether the command draws behind the node's content or over it.
    pub placement: DrawPlacement,
}

/// A run of recorded draw primitives from one draw command, kept together as one node.
#[derive(Clone, Debug, PartialEq)]
pub struct DrawRunNode {
    /// Whether the run draws before or after the children of its layer.
    pub phase: PrimitivePhase,
    /// Which draw command recorded these primitives. `None` only for runs
    /// with no per-command provenance (hand-built tests).
    pub command: Option<DrawCommandId>,
    /// The store keeps the recording when it lets go of the run, so the
    /// command can record into its buffers on a later update. A redraw
    /// records into it again only while the run is its one holder, which
    /// is what makes sharing sound.
    pub recording: Rc<CommandRecording>,
    /// The segments of the recording this run draws: one placement's part
    /// of a with-content command, or the whole recording.
    pub segments: Range<u32>,
    /// Content facts consumers keep asking per frame, answered while
    /// recording and never by rescanning.
    pub summary: DrawRunSummary,
}

/// What a run contains, answered while recording.
pub type DrawRunSummary = RecordingSummary;

impl DrawRunNode {
    /// Creates a run for `primitives` that has no draw command provenance.
    pub fn new(phase: PrimitivePhase, primitives: Vec<DrawPrimitive>) -> Self {
        Self::for_command(phase, None, primitives)
    }

    /// Creates a run for `primitives` recorded by the draw command `command`.
    pub fn for_command(
        phase: PrimitivePhase,
        command: Option<DrawCommandId>,
        primitives: Vec<DrawPrimitive>,
    ) -> Self {
        let recording = CommandRecording::from_primitives(primitives);
        let segments = recording.all_segments();
        Self::for_command_shared(phase, command, Rc::new(recording), segments)
    }

    /// Creates a run over `segments` of an existing shared `recording`, without copying it.
    pub fn for_command_shared(
        phase: PrimitivePhase,
        command: Option<DrawCommandId>,
        recording: Rc<CommandRecording>,
        segments: Range<u32>,
    ) -> Self {
        let summary = recording.summary_in(&segments);
        Self {
            phase,
            command,
            recording,
            segments,
            summary,
        }
    }

    /// The run's primitives, materialised from the recording in order.
    pub fn primitives(&self) -> impl Iterator<Item = DrawPrimitive> + '_ {
        self.recording.primitives(self.segments.clone())
    }

    /// Runs `visit` on the run's primitives in order, as [`Self::primitives`]
    /// yields them, without the iterator's step between segments.
    pub fn for_each_primitive(&self, visit: impl FnMut(DrawPrimitive)) {
        self.recording
            .for_each_primitive(self.segments.clone(), visit);
    }

    /// The rect every entry of the run can reach.
    pub fn coverage_rects(&self) -> impl Iterator<Item = Rect> + '_ {
        self.recording.coverage_rects(self.segments.clone())
    }

    /// Number of primitives in the run.
    pub fn len(&self) -> usize {
        self.recording.len_in(&self.segments)
    }

    /// Whether the run holds no primitives.
    pub fn is_empty(&self) -> bool {
        self.recording.is_empty_in(&self.segments)
    }

    // Whether the run puts nothing outside `bounds` of its layer.
    #[cfg(feature = "window-damage")]
    pub(crate) fn draws_within(&self, bounds: Rect) -> bool {
        !self.summary.has_shadow
            && self
                .recording
                .bounds()
                .is_none_or(|drawn| rect_within(drawn, bounds))
    }
}

#[cfg(feature = "window-damage")]
pub(crate) fn inflate_rect(rect: Rect, by: f32) -> Rect {
    Rect {
        x: rect.x - by,
        y: rect.y - by,
        width: rect.width + by * 2.0,
        height: rect.height + by * 2.0,
    }
}

#[cfg(feature = "window-damage")]
pub(crate) fn rect_within(inner: Rect, outer: Rect) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x + inner.width <= outer.x + outer.width
        && inner.y + inner.height <= outer.y + outer.height
}

#[cfg(test)]
#[path = "tests/graph_tests.rs"]
mod tests;
