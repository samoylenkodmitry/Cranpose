//! Compact text draw records for the GPU pipeline.

use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use cranpose_core::NodeId;
use cranpose_render_common::{
    glyph_reach::{InkSpread, glyph_part, glyph_part_edges},
    layer_paint::LayerPaint,
    text_paint::TextPaint,
    text_raster::TextRasterRequest,
};
use cranpose_ui::{
    TextStyle,
    text::{RenderString, SharedTextStyle},
};
use cranpose_ui_graphics::{Color, GraphicsLayer, Point, Rect, RenderHash};

use super::SnapAnchor;
use crate::geometry::SnapScale;

// A text's string as its draws carry it, with what drawing a cached glyph
// run reads of it and of its style on every frame: the present thread then
// loads neither for a text whose run it holds.
#[derive(Clone)]
pub(crate) struct DrawnText {
    string: Arc<RenderString>,
    hash: u64,
    gradient: bool,
    static_motion: bool,
    spread: InkSpread,
}

impl DrawnText {
    // `string` drawn in `style`, laid out as `layout`.
    pub(crate) fn of_laid_out(
        string: Arc<RenderString>,
        style: &TextStyle,
        layout: &cranpose_text::TextLayout,
    ) -> Self {
        let spread = InkSpread::of_text(style, string.span_styles(), layout);
        Self::of(string, style, spread)
    }

    // `string` drawn in `style`, its glyphs' ink spread by `spread`.
    pub(crate) fn of(string: Arc<RenderString>, style: &TextStyle, spread: InkSpread) -> Self {
        let paints_gradient = |span: &cranpose_ui::text::SpanStyle| {
            span.brush
                .as_ref()
                .is_some_and(|brush| !matches!(brush, cranpose_ui_graphics::Brush::Solid(_)))
        };
        let gradient = paints_gradient(&style.span_style)
            || string
                .span_styles()
                .iter()
                .any(|span| paints_gradient(&span.item));
        Self {
            hash: string.render_hash(),
            gradient,
            static_motion: style
                .paragraph_style
                .text_motion
                .unwrap_or(cranpose_ui::text::TextMotion::Static)
                == cranpose_ui::text::TextMotion::Static,
            spread,
            string,
        }
    }
}

const TEXT_FLAG_GRADIENT: u8 = 1 << 0;
const TEXT_FLAG_STATIC_MOTION: u8 = 1 << 1;
const TEXT_FLAG_HAS_CLIP: u8 = 1 << 2;
const TEXT_FLAG_HAS_SNAP_ANCHOR: u8 = 1 << 3;

fn pack_srgb8_color(color: Color) -> Option<[u8; 4]> {
    let channel = |v: f32| -> Option<u8> {
        if (0.0..=1.0).contains(&v) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "v is finite and in 0.0..=1.0, so v * 255.0 + 0.5 fits in u8"
            )]
            Some((v * 255.0 + 0.5) as u8)
        } else {
            None
        }
    };
    let rgba = [
        channel(color.0)?,
        channel(color.1)?,
        channel(color.2)?,
        channel(color.3)?,
    ];
    let round = Color::from_rgba_u8(rgba[0], rgba[1], rgba[2], rgba[3]);
    (round.0.to_bits() == color.0.to_bits()
        && round.1.to_bits() == color.1.to_bits()
        && round.2.to_bits() == color.2.to_bits()
        && round.3.to_bits() == color.3.to_bits())
    .then_some(rgba)
}

#[cold]
#[inline(never)]
fn plain_srgb8_extra(
    layer: &GraphicsLayer,
    spread: InkSpread,
    exact_color: Option<Color>,
    snap_step: f32,
) -> Option<Box<TextDrawExtra>> {
    Some(Box::new(TextDrawExtra {
        layer_paint: LayerPaint::of(layer),
        spread,
        exact_color,
        scale: 1.0,
        snap_step,
    }))
}

#[derive(Clone)]
struct TextDrawExtra {
    layer_paint: LayerPaint,
    spread: InkSpread,
    exact_color: Option<Color>,
    scale: f32,
    snap_step: f32,
}

impl TextDrawExtra {
    fn is_default(&self) -> bool {
        self.layer_paint == LayerPaint::NONE
            && self.spread == InkSpread::default()
            && self.exact_color.is_none()
            && self.scale.to_bits() == 1.0f32.to_bits()
            && self.snap_step.to_bits() == 1.0f32.to_bits()
    }
}

pub(crate) struct TextDrawInit {
    pub node_id: NodeId,
    pub rect: Rect,
    pub snap_anchor: Option<SnapAnchor>,
    pub text: DrawnText,
    pub layout: cranpose_text::TextLayout,
    pub color: Color,
    pub layer_paint: LayerPaint,
    pub text_style: SharedTextStyle,
    pub font_size: f32,
    pub scale: f32,
    pub clip: Option<Rect>,
}

#[derive(Clone)]
pub(crate) struct TextDraw {
    pub node_id: NodeId,
    string: Arc<RenderString>,
    text_hash: u64,
    pub text_style: SharedTextStyle,
    // `text_style`'s `TextStyle::render_hash`, hashed once per text.
    pub style_hash: u64,
    extra: Option<Box<TextDrawExtra>>,
    // The lines and glyphs, from `rect`'s top left corner.
    pub layout: cranpose_text::TextLayout,
    pub rect: Rect,
    clip_rect: Rect,
    snap_origin: Point,
    pub font_size: f32,
    color_rgba8: [u8; 4],
    flags: u8,
}

const _: () = assert!(size_of::<TextDraw>() <= 128, "TextDraw stays at most 128 B");

impl TextDraw {
    // Fast constructor for a plain text draw whose color is quantized to
    // 8-bit sRGB directly without an intermediate float round-trip. `paint`
    // is the paint of `node`.
    pub(crate) fn plain_srgb8(
        node: &cranpose_render_common::graph::TextPrimitiveNode,
        paint: &TextPaint,
        rect: Rect,
        snap_anchor: Option<SnapAnchor>,
        clip: Option<Rect>,
        layer: &GraphicsLayer,
    ) -> Self {
        let string = Arc::clone(&node.render_text);
        let text_hash = string.render_hash();
        let mut flags = 0;
        if paint.static_motion {
            flags |= TEXT_FLAG_STATIC_MOTION;
        }
        let clip_rect = match clip {
            Some(r) => {
                flags |= TEXT_FLAG_HAS_CLIP;
                r
            }
            None => Rect::default(),
        };
        let (snap_origin, snap_step) = match snap_anchor {
            Some(anchor) => {
                flags |= TEXT_FLAG_HAS_SNAP_ANCHOR;
                (anchor.origin, anchor.device_pixel_step)
            }
            None => (Point::default(), 1.0),
        };
        let (color_rgba8, exact_color) = match paint.color_rgba8() {
            Some(rgba) => (rgba, None),
            None => ([0; 4], Some(paint.color.srgb_8bit())),
        };
        let painted_layer = !std::ptr::eq(layer, &GraphicsLayer::DEFAULT)
            && (layer.alpha.to_bits() != 1.0_f32.to_bits() || layer.color_filter.is_some());
        let extra = if !painted_layer
            && paint.spread == InkSpread::default()
            && exact_color.is_none()
            && snap_step.to_bits() == 1.0f32.to_bits()
        {
            None
        } else {
            plain_srgb8_extra(layer, paint.spread, exact_color, snap_step)
        };
        Self {
            node_id: node.node_id(),
            string,
            text_hash,
            text_style: node.text_style.clone(),
            style_hash: paint.style_hash,
            extra,
            layout: node.layout().clone(),
            rect,
            clip_rect,
            snap_origin,
            font_size: paint.font_size,
            color_rgba8,
            flags,
        }
    }

    #[inline]
    pub(crate) fn new(init: TextDrawInit) -> Self {
        let mut flags = 0;
        if init.text.gradient {
            flags |= TEXT_FLAG_GRADIENT;
        }
        if init.text.static_motion {
            flags |= TEXT_FLAG_STATIC_MOTION;
        }
        let clip_rect = match init.clip {
            Some(rect) => {
                flags |= TEXT_FLAG_HAS_CLIP;
                rect
            }
            None => Rect::default(),
        };
        let (snap_origin, snap_step) = match init.snap_anchor {
            Some(anchor) => {
                flags |= TEXT_FLAG_HAS_SNAP_ANCHOR;
                (anchor.origin, anchor.device_pixel_step)
            }
            None => (Point::default(), 1.0),
        };
        let (color_rgba8, exact_color) = match pack_srgb8_color(init.color) {
            Some(rgba) => (rgba, None),
            None => ([0; 4], Some(init.color)),
        };
        let extra = if init.layer_paint == LayerPaint::NONE
            && init.text.spread == InkSpread::default()
            && exact_color.is_none()
            && init.scale.to_bits() == 1.0f32.to_bits()
            && snap_step.to_bits() == 1.0f32.to_bits()
        {
            None
        } else {
            Some(Box::new(TextDrawExtra {
                layer_paint: init.layer_paint,
                spread: init.text.spread,
                exact_color,
                scale: init.scale,
                snap_step,
            }))
        };
        Self {
            node_id: init.node_id,
            string: init.text.string,
            text_hash: init.text.hash,
            style_hash: init.text_style.render_hash(),
            text_style: init.text_style,
            extra,
            layout: init.layout,
            rect: init.rect,
            clip_rect,
            snap_origin,
            font_size: init.font_size,
            color_rgba8,
            flags,
        }
    }

    fn extra_mut(&mut self) -> &mut TextDrawExtra {
        self.extra.get_or_insert_with(|| {
            Box::new(TextDrawExtra {
                layer_paint: LayerPaint::NONE,
                spread: InkSpread::default(),
                exact_color: None,
                scale: 1.0,
                snap_step: 1.0,
            })
        })
    }

    fn prune_default_extra(&mut self) {
        if self.extra.as_deref().is_some_and(TextDrawExtra::is_default) {
            self.extra = None;
        }
    }

    #[inline]
    pub(crate) fn string(&self) -> &Arc<RenderString> {
        &self.string
    }

    #[inline]
    pub(crate) fn text_render_hash(&self) -> u64 {
        self.text_hash
    }

    #[inline]
    pub(crate) fn has_glyphs(&self) -> bool {
        self.layout.has_glyphs()
    }

    #[inline]
    pub(crate) fn has_gradient(&self) -> bool {
        (self.flags & TEXT_FLAG_GRADIENT) != 0
    }

    #[inline]
    pub(crate) fn static_motion(&self) -> bool {
        (self.flags & TEXT_FLAG_STATIC_MOTION) != 0
    }

    #[inline]
    pub(crate) fn clip(&self) -> Option<Rect> {
        ((self.flags & TEXT_FLAG_HAS_CLIP) != 0).then_some(self.clip_rect)
    }

    pub(crate) fn set_clip(&mut self, clip: Option<Rect>) {
        match clip {
            Some(rect) => {
                self.flags |= TEXT_FLAG_HAS_CLIP;
                self.clip_rect = rect;
            }
            None => {
                self.flags &= !TEXT_FLAG_HAS_CLIP;
                self.clip_rect = Rect::default();
            }
        }
    }

    #[inline]
    pub(crate) fn has_snap_anchor(&self) -> bool {
        (self.flags & TEXT_FLAG_HAS_SNAP_ANCHOR) != 0
    }

    #[inline]
    pub(crate) fn snap_origin(&self) -> Option<Point> {
        self.has_snap_anchor().then_some(self.snap_origin)
    }

    #[inline]
    pub(crate) fn snap_anchor(&self) -> Option<SnapAnchor> {
        self.has_snap_anchor().then(|| SnapAnchor {
            origin: self.snap_origin,
            device_pixel_step: self.extra.as_deref().map_or(1.0, |e| e.snap_step),
        })
    }

    pub(crate) fn set_snap_anchor(&mut self, anchor: Option<SnapAnchor>) {
        match anchor {
            Some(anchor) => {
                self.flags |= TEXT_FLAG_HAS_SNAP_ANCHOR;
                self.snap_origin = anchor.origin;
                if anchor.device_pixel_step.to_bits() != 1.0f32.to_bits() {
                    self.extra_mut().snap_step = anchor.device_pixel_step;
                } else if let Some(extra) = self.extra.as_deref_mut() {
                    extra.snap_step = 1.0;
                    self.prune_default_extra();
                }
            }
            None => {
                self.flags &= !TEXT_FLAG_HAS_SNAP_ANCHOR;
                self.snap_origin = Point::default();
                if let Some(extra) = self.extra.as_deref_mut() {
                    extra.snap_step = 1.0;
                    self.prune_default_extra();
                }
            }
        }
    }

    #[inline]
    pub(crate) fn is_plain_extra(&self) -> bool {
        self.extra.is_none()
    }

    #[inline]
    pub(crate) fn color_rgba8_bits(&self) -> u32 {
        u32::from_ne_bytes(self.color_rgba8)
    }

    #[inline]
    pub(crate) fn color(&self) -> Color {
        if let Some(exact) = self.extra.as_deref().and_then(|e| e.exact_color) {
            return exact;
        }
        Color::from_rgba_u8(
            self.color_rgba8[0],
            self.color_rgba8[1],
            self.color_rgba8[2],
            self.color_rgba8[3],
        )
    }

    #[inline]
    pub(crate) fn layer_paint(&self) -> &LayerPaint {
        static NONE: LayerPaint = LayerPaint::NONE;
        self.extra.as_deref().map_or(&NONE, |e| &e.layer_paint)
    }

    #[inline]
    pub(crate) fn scale(&self) -> f32 {
        self.extra.as_deref().map_or(1.0, |e| e.scale)
    }

    #[inline]
    pub(crate) fn raster_scale(&self, root_scale: f32) -> Option<f32> {
        let Some(extra) = self.extra.as_deref() else {
            return Some(root_scale);
        };
        let scaled = extra.scale * root_scale;
        (scaled.is_finite() && scaled > 0.0).then_some(scaled)
    }

    #[inline]
    pub(crate) fn spread(&self) -> InkSpread {
        self.extra
            .as_deref()
            .map_or_else(InkSpread::default, |e| e.spread)
    }

    #[cfg(test)]
    pub(crate) fn set_scale(&mut self, scale: f32) {
        if scale.to_bits() != 1.0f32.to_bits() {
            self.extra_mut().scale = scale;
        } else if let Some(extra) = self.extra.as_deref_mut() {
            extra.scale = 1.0;
            self.prune_default_extra();
        }
    }

    // The text laid out in `rect` at `scale` device pixels per logical pixel.
    pub(crate) fn raster_request(&self, rect: Rect, scale: f32) -> TextRasterRequest<'_> {
        TextRasterRequest::new(
            &self.layout,
            self.string.as_ref(),
            rect,
            &self.text_style,
            self.color(),
            scale,
        )
        .with_layer_paint(self.layer_paint())
    }

    // Hashes the colors of the glyphs: `color` and the paint over it.
    #[cfg_attr(
        not(target_arch = "wasm32"),
        expect(
            clippy::inline_always,
            reason = "two-field paint hash shared by hot text cache key and cold paragraph cache"
        )
    )]
    #[cfg_attr(not(target_arch = "wasm32"), inline(always))]
    pub(crate) fn hash_glyph_paint<H: Hasher>(&self, state: &mut H) {
        self.color().render_hash().hash(state);
        self.layer_paint().hash(state);
    }

    // The part of `rect`, where the text draws from its top left corner at
    // `scale` units of `rect` a layout pixel, in which its glyphs and their
    // shadows draw.
    pub(crate) fn glyph_reach(&self, rect: Rect, scale: f32) -> Rect {
        glyph_part(rect, &self.layout, scale, self.spread())
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn logical_geometry(&self, snap: SnapScale) -> Option<(Rect, f32)> {
        if !self.has_glyphs()
            || self.rect.width <= 0.0
            || self.rect.height <= 0.0
            || !snap.is_valid()
        {
            return None;
        }
        let text_scale = self.raster_scale(snap.raw())?;
        let logical_rect = match self.snap_origin() {
            Some(origin) => {
                let delta = snap.delta(origin);
                self.rect.translate(delta.x, delta.y)
            }
            None => self.rect,
        };
        Some((logical_rect, text_scale))
    }

    // Logical-space glyph reach box `[x0, y0, x1, y1]` clipped by `self.clip()`,
    // or `[inf, inf, -inf, -inf]` when empty.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn reach_box(&self, rect: Rect) -> [f32; 4] {
        let b = glyph_part_edges(
            rect,
            &self.layout,
            self.extra
                .as_deref()
                .map(|extra| (extra.scale, extra.spread)),
        );
        let b = match self.clip() {
            Some(clip) => [
                b[0].max(clip.x),
                b[1].max(clip.y),
                b[2].min(clip.x + clip.width),
                b[3].min(clip.y + clip.height),
            ],
            None => b,
        };
        if b[2] > b[0] && b[3] > b[1] {
            b
        } else {
            [
                f32::INFINITY,
                f32::INFINITY,
                f32::NEG_INFINITY,
                f32::NEG_INFINITY,
            ]
        }
    }
}
