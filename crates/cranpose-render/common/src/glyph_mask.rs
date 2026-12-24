//! Glyph masks: the coverage of a glyph at one size, drawn filled or stroked
//! and with the weight or slant a face lacks synthesized, and the cache the
//! renderers keep them in.

use std::{hash::Hash, sync::Arc};

use ab_glyph_rasterizer::{Rasterizer, point};
use cranpose_core::collections::{bounded_lru::BoundedLruCache, recent_slots::RecentSlots};
use cranpose_text::{
    FontHinting, GlyphId, GlyphOutline, OutlineSegment, OutlineTransform, Typeface,
};
use cranpose_ui::text::TextMotion;
#[cfg(feature = "color-glyphs")]
use cranpose_ui_graphics::Color;
use cranpose_ui_graphics::whole;
use tiny_skia::{LineCap, LineJoin, PathBuilder, PathSegment, Stroke};

use crate::text_mask_gamma::unit_to_u8;
#[cfg(feature = "color-glyphs")]
use crate::{color_glyph::ColorGlyph, text_glyphs::PlacedGlyph};

// Compose's stroke miter limit for stroked text.
pub(crate) const STROKE_MITER_LIMIT: f32 = 4.0;

/// How a glyph is drawn: filled, or stroked `stroke` device pixels wide,
/// grown by `embolden` device pixels for a synthesized bold and slanted by
/// `skew` for a synthesized italic.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlyphRaster {
    /// The stroke width of stroked text, `None` for filled.
    pub stroke: Option<f32>,
    /// How much a synthesized bold widens each stroke of the glyph, 0 for
    /// none: the stroke Skia's fake bold adds around the outline.
    pub embolden: f32,
    /// How far right a unit of height moves the outline, 0 for none.
    pub skew: f32,
    /// How the outline moves onto the grid of pixels.
    pub hinting: FontHinting,
}

// The sign of a size, which no size has, in the key of a hinted glyph.
#[cfg(feature = "font-hinting")]
const HINTED: u32 = 1 << 31;

/// Identifies one glyph mask: the face, the glyph, its size and how it is
/// drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GlyphMaskKey {
    /// The face's [`Typeface::content_hash`].
    pub font_hash: u64,
    /// The glyph.
    pub glyph_id: u32,
    /// Bits of the size in device pixels per em, negative for a glyph whose
    /// outline moves onto the grid of pixels.
    pub size_bits: u32,
    /// Bits of the stroke width, 0 for a filled glyph.
    pub stroke_bits: u32,
    /// Bits of the synthesized bold's growth.
    pub embolden_bits: u32,
    /// Bits of the synthesized italic's skew.
    pub skew_bits: u32,
}

impl GlyphMaskKey {
    /// The key of `glyph` of `typeface` at `size` device pixels per em drawn
    /// as `raster` says.
    pub fn of(typeface: &Typeface, glyph: GlyphId, size: f32, raster: GlyphRaster) -> Self {
        Self {
            font_hash: typeface.content_hash(),
            glyph_id: glyph.0,
            size_bits: match raster.hinting {
                FontHinting::None => size.to_bits(),
                #[cfg(feature = "font-hinting")]
                FontHinting::Slight => size.to_bits() | HINTED,
            },
            stroke_bits: raster.stroke.map_or(0, f32::to_bits),
            embolden_bits: raster.embolden.to_bits(),
            skew_bits: raster.skew.to_bits(),
        }
    }

    // The key of `glyph` in the face, the size and the drawing of this one.
    pub(crate) fn with_glyph(self, glyph: GlyphId) -> Self {
        Self {
            glyph_id: glyph.0,
            ..self
        }
    }

    fn glyph(&self) -> GlyphId {
        GlyphId(self.glyph_id)
    }

    fn raster(&self) -> GlyphRaster {
        GlyphRaster {
            stroke: (self.stroke_bits != 0).then(|| f32::from_bits(self.stroke_bits)),
            embolden: f32::from_bits(self.embolden_bits),
            skew: f32::from_bits(self.skew_bits),
            #[cfg(feature = "font-hinting")]
            hinting: if self.size_bits & HINTED == 0 {
                FontHinting::None
            } else {
                FontHinting::Slight
            },
            #[cfg(not(feature = "font-hinting"))]
            hinting: FontHinting::None,
        }
    }

    // Device pixels per em.
    fn size(&self) -> f32 {
        f32::from_bits(self.size_bits).abs()
    }

    /// Whether the glyph is filled with no synthesis, as a glyph atlas holds it.
    pub fn is_plain_fill(self) -> bool {
        self.stroke_bits == 0 && self.embolden_bits == 0 && self.skew_bits == 0
    }
}

/// A glyph's coverage: a byte a pixel, row by row, 255 covering the pixel
/// whole, and where its box sits from the glyph's origin.
#[derive(Clone, Debug, PartialEq)]
pub struct GlyphMask {
    /// `width` times `height` coverage bytes.
    pub alpha: Arc<[u8]>,
    /// The box's width in pixels.
    pub width: usize,
    /// The box's height in pixels.
    pub height: usize,
    /// How far right of the glyph's origin the box starts.
    pub left: i32,
    /// How far below the baseline the box starts; negative above it.
    pub top: i32,
    /// The part of the box whose pixels hold coverage.
    pub ink: GlyphInk,
}

/// The rows and columns of a glyph mask whose pixels hold coverage, counted
/// from the box's top left corner, `right` and `bottom` excluded. A mask
/// box holds the outline's bounds rounded out to whole pixels, so a row or
/// a column at its edge can hold no coverage at all. A mask that covers no
/// pixel has an empty ink box at its corner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlyphInk {
    /// The first column that holds coverage.
    pub left: usize,
    /// The first row that holds coverage.
    pub top: usize,
    /// The column after the last that holds coverage.
    pub right: usize,
    /// The row after the last that holds coverage.
    pub bottom: usize,
}

impl GlyphInk {
    /// The ink of `alpha`, a mask's coverage bytes `width` a row.
    pub fn of(alpha: &[u8], width: usize) -> Self {
        let mut ink: Option<Self> = None;
        for (y, row) in alpha.chunks_exact(width.max(1)).enumerate() {
            let Some(first) = row.iter().position(|&coverage| coverage != 0) else {
                continue;
            };
            let last = row
                .iter()
                .rposition(|&coverage| coverage != 0)
                .unwrap_or(first);
            ink = Some(match ink {
                None => Self {
                    left: first,
                    top: y,
                    right: last + 1,
                    bottom: y + 1,
                },
                Some(ink) => Self {
                    left: ink.left.min(first),
                    top: ink.top,
                    right: ink.right.max(last + 1),
                    bottom: y + 1,
                },
            });
        }
        ink.unwrap_or_default()
    }
}

/// The mask of `glyph` of `typeface` at `size` device pixels per em drawn as
/// `raster` says, its origin on a whole pixel. `None` for a glyph that
/// covers no pixel, such as a space.
pub fn rasterize_glyph(
    typeface: &Typeface,
    glyph: GlyphId,
    size: f32,
    raster: GlyphRaster,
    rasterizer: &mut Rasterizer,
) -> Option<GlyphMask> {
    let transform = OutlineTransform {
        size,
        skew: raster.skew,
        hinting: raster.hinting,
        ..OutlineTransform::default()
    };
    let outline = GlyphOutline::of(typeface, glyph, transform)?;
    let stroked = match raster.stroke {
        Some(width) if width.is_finite() && width > 0.0 => Some((width, StrokeKind::Stroke)),
        _ if raster.embolden > 0.0 => Some((raster.embolden, StrokeKind::StrokeAndFill)),
        _ => None,
    };
    outline_mask(&outline, stroked, rasterizer)
}

#[derive(Clone, Copy)]
enum StrokeKind {
    // The outline stroked, as `TextDrawStyle::Stroke` draws it.
    Stroke,
    // The outline filled and stroked, as Skia's fake bold draws it.
    StrokeAndFill,
}

// The outline filled, or stroked as wide as `stroked` says, in a box that
// holds the stroke too.
fn outline_mask(
    outline: &GlyphOutline,
    stroked: Option<(f32, StrokeKind)>,
    rasterizer: &mut Rasterizer,
) -> Option<GlyphMask> {
    let pad = stroked.map_or(0, |(width, _)| {
        whole::to_i32(whole::ceil(width * 0.5 * STROKE_MITER_LIMIT)).max(1) + 1
    });
    let padding = usize::try_from(pad).ok()?;
    let width = usize_of(outline.width()) + 2 * padding;
    let height = usize_of(outline.height()) + 2 * padding;
    if width == 0 || height == 0 {
        return None;
    }
    let mut alpha = vec![0u8; width * height];
    if !matches!(stroked, Some((_, StrokeKind::Stroke))) {
        outline.draw(rasterizer, |x, y, coverage| {
            let at = (usize_of(y) + padding) * width + usize_of(x) + padding;
            if let Some(pixel) = alpha.get_mut(at) {
                *pixel = unit_to_u8(coverage);
            }
        });
    }
    if let Some((stroke_width, _)) = stroked
        && let Some(stroke) = stroke_outline(outline, f32_of(pad), stroke_width)
    {
        rasterizer.reset(width, height);
        draw_closed(&stroke, rasterizer);
        rasterizer.for_each_pixel_2d(|x, y, coverage| {
            if let Some(pixel) = alpha.get_mut(usize_of(y) * width + usize_of(x)) {
                let under = f32::from(*pixel) / 255.0;
                *pixel = unit_to_u8(under + (1.0 - under) * coverage.min(1.0));
            }
        });
    }
    let ink = GlyphInk::of(&alpha, width);
    Some(GlyphMask {
        alpha: alpha.into(),
        width,
        height,
        left: outline.left() - pad,
        top: outline.top() - pad,
        ink,
    })
}

// What a stroke `width` wide along the outline covers, moved `pad` pixels
// right and down.
fn stroke_outline(outline: &GlyphOutline, pad: f32, width: f32) -> Option<tiny_skia::Path> {
    let stroke = Stroke {
        width,
        line_cap: LineCap::Butt,
        line_join: LineJoin::Miter,
        miter_limit: STROKE_MITER_LIMIT,
        ..Stroke::default()
    };
    outline_path(outline, (pad, pad))?.stroke(&stroke, 1.0)
}

// Adds the contours of `path` to the drawing of `rasterizer`, each closed.
fn draw_closed(path: &tiny_skia::Path, rasterizer: &mut Rasterizer) {
    let at = |to: tiny_skia::Point| point(to.x, to.y);
    let mut start = point(0.0, 0.0);
    let mut pen = start;
    for segment in path.segments().chain([PathSegment::Close]) {
        match segment {
            PathSegment::MoveTo(to) => {
                rasterizer.draw_line(pen, start);
                start = at(to);
                pen = start;
            }
            PathSegment::LineTo(to) => {
                rasterizer.draw_line(pen, at(to));
                pen = at(to);
            }
            PathSegment::QuadTo(control, to) => {
                rasterizer.draw_quad(pen, at(control), at(to));
                pen = at(to);
            }
            PathSegment::CubicTo(first, second, to) => {
                rasterizer.draw_cubic(pen, at(first), at(second), at(to));
                pen = at(to);
            }
            PathSegment::Close => {
                rasterizer.draw_line(pen, start);
                pen = start;
            }
        }
    }
}

// The outline as a path moved `right` and `down`, each contour closed.
pub(crate) fn outline_path(
    outline: &GlyphOutline,
    (right, down): (f32, f32),
) -> Option<tiny_skia::Path> {
    let mut builder = PathBuilder::new();
    let mut pen = None;
    let moved = |point: cranpose_ui_graphics::Point| (point.x + right, point.y + down);
    for segment in outline.segments() {
        let (start, end) = match segment {
            OutlineSegment::Line(a, b) | OutlineSegment::Quad(a, _, b) => (a, b),
            OutlineSegment::Cubic(a, _, _, b) => (a, b),
        };
        if pen != Some(start) {
            if pen.is_some() {
                builder.close();
            }
            let (x, y) = moved(start);
            builder.move_to(x, y);
        }
        match segment {
            OutlineSegment::Line(_, b) => {
                let (x, y) = moved(b);
                builder.line_to(x, y);
            }
            OutlineSegment::Quad(_, c, b) => {
                let ((cx, cy), (x, y)) = (moved(c), moved(b));
                builder.quad_to(cx, cy, x, y);
            }
            OutlineSegment::Cubic(_, c0, c1, b) => {
                let ((ax, ay), (bx, by), (x, y)) = (moved(c0), moved(c1), moved(b));
                builder.cubic_to(ax, ay, bx, by, x, y);
            }
        }
        pen = Some(end);
    }
    builder.close();
    builder.finish()
}

/// Counters of a [`GlyphMaskCache`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlyphMaskCacheStats {
    /// Glyphs held: masks, and glyphs drawn in the colors of their fonts.
    pub entries: usize,
    /// Bytes of the pixels of the glyphs held.
    pub bytes: usize,
    /// Lookups that found their glyph.
    pub hits: u64,
    /// Lookups that drew their glyph.
    pub misses: u64,
}

// Where a glyph's mask box sits from the glyph's origin, its size and the
// part of it that holds coverage.
#[derive(Clone, Copy)]
pub(crate) struct MaskPlacement {
    pub(crate) left: i32,
    pub(crate) top: i32,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) ink: GlyphInk,
}

// What a cache keeps of a glyph.
pub(crate) trait KeptGlyph {
    // The bytes of its pixels.
    fn bytes(&self) -> usize;
}

impl KeptGlyph for GlyphMask {
    fn bytes(&self) -> usize {
        self.alpha.len()
    }
}

// The glyphs kept, masks or their colors, bounded by their count and by the
// bytes of their pixels.
struct KeptGlyphs<K, T> {
    glyphs: BoundedLruCache<K, Option<T>>,
    most_bytes: usize,
    bytes: usize,
}

impl<K: Eq + Hash, T: KeptGlyph> KeptGlyphs<K, T> {
    // No glyphs yet, with room for `capacity`.
    fn new(capacity: usize, most_bytes: usize) -> Self {
        Self {
            glyphs: BoundedLruCache::with_capacity_at_least_one(capacity),
            most_bytes,
            bytes: 0,
        }
    }

    // The glyph under `key`, or the one `draw` draws, kept in place of the
    // glyphs used longest ago when the bounds leave it no room.
    #[inline]
    fn find_or_draw(&mut self, key: K, draw: impl FnOnce() -> Option<T>) -> Option<&T> {
        let Self {
            glyphs,
            most_bytes,
            bytes,
        } = self;
        glyphs
            .find_or_insert_with(key, |glyphs| {
                let drawn = draw();
                *bytes += glyph_bytes(drawn.as_ref());
                make_room(glyphs, *most_bytes, bytes);
                drawn
            })
            .as_ref()
    }
}

// Drops the glyphs used longest ago until the others leave room for one more
// and `bytes`, theirs with the new one's, keep to `most_bytes`.
#[inline(never)]
fn make_room<K: Eq + Hash, T: KeptGlyph>(
    glyphs: &mut BoundedLruCache<K, Option<T>>,
    most_bytes: usize,
    bytes: &mut usize,
) {
    while glyphs.len() == glyphs.cap().get() || *bytes > most_bytes {
        let Some((_, glyph)) = glyphs.pop_lru() else {
            return;
        };
        *bytes -= glyph_bytes(glyph.as_ref());
    }
}

impl KeptGlyphs<GlyphMaskKey, GlyphMask> {
    // The mask under `key`, drawn from `typeface` when the cache lacks it.
    fn mask(
        &mut self,
        key: GlyphMaskKey,
        typeface: &Typeface,
        miss: (&mut Rasterizer, &mut u64),
    ) -> Option<&GlyphMask> {
        self.find_or_draw(key, || drawn_mask(key, typeface, miss))
    }
}

fn glyph_bytes<T: KeptGlyph>(glyph: Option<&T>) -> usize {
    glyph.map_or(0, KeptGlyph::bytes)
}

type RecentPlacements = RecentSlots<GlyphMaskKey, Option<MaskPlacement>>;

// A glyph in the colors of its font, with the color of the text where a part
// of the glyph takes it.
#[cfg(feature = "color-glyphs")]
type ColorGlyphKey = (GlyphMaskKey, Option<[u8; 3]>);

/// The masks glyphs were drawn with lately, so a glyph drawn again is not
/// rasterized again. A glyph that covers no pixel is kept as such.
pub struct GlyphMaskCache {
    masks: KeptGlyphs<GlyphMaskKey, GlyphMask>,
    // The glyphs drawn in the colors of their fonts, as many of them and as
    // many bytes of them as of masks, from the first one on. A glyph with a
    // part in the color of the text has one drawing for each such color.
    #[cfg(feature = "color-glyphs")]
    colored: Option<Box<KeptGlyphs<ColorGlyphKey, ColorGlyph>>>,
    // The placements of the masks this frame looked up, by glyph id: a frame
    // repeats its glyphs, and a lookup in `masks` hashes the key and moves
    // the mask up the recency order, where the frame's first lookup already
    // put it. Only an atlas reads placements, so the table takes its room at
    // the first one.
    recent: Option<Box<RecentPlacements>>,
    rasterizer: Rasterizer,
    // How the masks of text that does not move are hinted.
    static_hinting: FontHinting,
    lookups: u64,
    misses: u64,
}

impl GlyphMaskCache {
    /// A cache that holds up to `capacity` masks, and at least one.
    pub fn with_capacity_at_least_one(capacity: usize) -> Self {
        Self {
            masks: KeptGlyphs::new(capacity, usize::MAX),
            #[cfg(feature = "color-glyphs")]
            colored: None,
            recent: None,
            rasterizer: Rasterizer::new(0, 0),
            static_hinting: FontHinting::None,
            lookups: 0,
            misses: 0,
        }
    }

    /// The cache holding up to `bytes` bytes of coverage as well, or one
    /// larger mask.
    #[must_use]
    pub fn with_most_bytes(mut self, bytes: usize) -> Self {
        self.masks.most_bytes = bytes;
        self
    }

    /// The cache whose glyphs of text that does not move draw with `hinting`.
    #[must_use]
    pub fn with_static_hinting(mut self, hinting: FontHinting) -> Self {
        self.static_hinting = hinting;
        self
    }

    // How the glyphs of a text in `motion` are hinted: the outlines of a text
    // that moves or scales keep their shape, as in Compose.
    pub(crate) fn hinting(&self, motion: TextMotion) -> FontHinting {
        match motion {
            TextMotion::Static => self.static_hinting,
            TextMotion::Animated => FontHinting::None,
        }
    }

    /// Current counters.
    pub fn stats(&self) -> GlyphMaskCacheStats {
        #[cfg(feature = "color-glyphs")]
        let (colored, color_bytes) = self
            .colored
            .as_ref()
            .map_or((0, 0), |colored| (colored.glyphs.len(), colored.bytes));
        #[cfg(not(feature = "color-glyphs"))]
        let (colored, color_bytes) = (0, 0);
        GlyphMaskCacheStats {
            entries: self.masks.glyphs.len() + colored,
            bytes: self.masks.bytes + color_bytes,
            hits: self.lookups - self.misses,
            misses: self.misses,
        }
    }

    /// The mask of `glyph` of `typeface` at `size` device pixels per em drawn
    /// as `raster` says, drawn now when the cache lacks it. `None` for a
    /// glyph that covers no pixel.
    pub fn mask(
        &mut self,
        typeface: &Typeface,
        glyph: GlyphId,
        size: f32,
        raster: GlyphRaster,
    ) -> Option<&GlyphMask> {
        self.mask_of(GlyphMaskKey::of(typeface, glyph, size, raster), typeface)
    }

    // The mask under `key`, a glyph of `typeface`, as `mask` finds it.
    #[inline]
    pub(crate) fn mask_of(&mut self, key: GlyphMaskKey, typeface: &Typeface) -> Option<&GlyphMask> {
        self.lookups += 1;
        let miss = (&mut self.rasterizer, &mut self.misses);
        self.masks.mask(key, typeface, miss)
    }

    // `placed` in the colors of its font, drawn now when the cache lacks it;
    // `None` for a glyph without colors. A stroke and a synthesized bold
    // leave it as it is.
    #[cfg(feature = "color-glyphs")]
    pub(crate) fn colored(&mut self, placed: &PlacedGlyph<'_>) -> Option<&ColorGlyph> {
        let key = GlyphMaskKey {
            stroke_bits: 0,
            embolden_bits: 0,
            ..placed.key
        };
        let Color(red, green, blue, _) = placed.paint.text_color;
        let text_color = [red, green, blue].map(unit_to_u8);
        let masks = &self.masks;
        let colored = self.colored.get_or_insert_with(|| {
            Box::new(KeptGlyphs::new(masks.glyphs.cap().get(), masks.most_bytes))
        });
        self.lookups += 1;
        let mut drawn = None;
        let kept = [(key, None), (key, Some(text_color))]
            .into_iter()
            .find(|key| colored.glyphs.contains(key));
        let key = kept.unwrap_or_else(|| {
            self.misses += 1;
            let shape = (key.size(), key.raster().skew);
            drawn = ColorGlyph::of(placed.typeface, key.glyph(), shape, text_color);
            let own = drawn.as_ref().is_some_and(|glyph| glyph.takes_text_color);
            (key, own.then_some(text_color))
        });
        colored.find_or_draw(key, || drawn)
    }

    /// Starts a frame: its first lookup of each glyph moves the glyph's mask
    /// up the cache's recency order again.
    pub fn begin_frame(&mut self) {
        if let Some(recent) = &mut self.recent {
            recent.clear();
        }
    }

    // Borrows the placement table once across a run, so per-glyph hits skip
    // its lazy initialization.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn placer(&mut self) -> GlyphPlacer<'_> {
        let Self {
            masks,
            recent,
            rasterizer,
            lookups,
            misses,
            ..
        } = self;
        let recent = recent.get_or_insert_with(|| Box::new(RecentSlots::new()));
        GlyphPlacer {
            masks,
            recent,
            rasterizer,
            lookups,
            misses,
        }
    }

    // The placement of the mask under `key`, a glyph of `typeface`, from this
    // frame's table.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn placement(
        &mut self,
        key: GlyphMaskKey,
        typeface: &Typeface,
    ) -> Option<MaskPlacement> {
        let Self {
            masks,
            recent,
            rasterizer,
            lookups,
            misses,
            ..
        } = self;
        let recent = recent.get_or_insert_with(|| Box::new(RecentSlots::new()));
        *lookups += 1;
        if let Some(placement) = recent.get(key.glyph_id, &key) {
            return placement;
        }
        let placement = masks
            .mask(key, typeface, (rasterizer, misses))
            .map(|mask| MaskPlacement {
                left: mask.left,
                top: mask.top,
                width: mask.width,
                height: mask.height,
                ink: mask.ink,
            });
        recent.put(key.glyph_id, key, placement);
        placement
    }

    /// The mask under `key`, drawn again when it has left the cache. `None`
    /// for a glyph that covers no pixel or that comes from none of
    /// `typefaces`.
    pub fn mask_under(&mut self, key: &GlyphMaskKey, typefaces: &[Typeface]) -> Option<&GlyphMask> {
        let typeface = typefaces
            .iter()
            .find(|typeface| typeface.content_hash() == key.font_hash)?;
        self.mask_of(*key, typeface)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct GlyphPlacer<'a> {
    masks: &'a mut KeptGlyphs<GlyphMaskKey, GlyphMask>,
    recent: &'a mut RecentPlacements,
    rasterizer: &'a mut Rasterizer,
    lookups: &'a mut u64,
    misses: &'a mut u64,
}

#[cfg(not(target_arch = "wasm32"))]
impl GlyphPlacer<'_> {
    // The placement of the mask under `key`, a glyph of `typeface`.
    #[inline]
    pub(crate) fn lookup(
        &mut self,
        key: GlyphMaskKey,
        typeface: &Typeface,
    ) -> Option<MaskPlacement> {
        *self.lookups += 1;
        if let Some(placement) = self.recent.get(key.glyph_id, &key) {
            return placement;
        }
        self.lookup_miss(key, typeface)
    }

    #[cold]
    #[inline(never)]
    fn lookup_miss(&mut self, key: GlyphMaskKey, typeface: &Typeface) -> Option<MaskPlacement> {
        let placement = self
            .masks
            .mask(key, typeface, (self.rasterizer, self.misses))
            .map(|mask| MaskPlacement {
                left: mask.left,
                top: mask.top,
                width: mask.width,
                height: mask.height,
                ink: mask.ink,
            });
        self.recent.put(key.glyph_id, key, placement);
        placement
    }
}

// Draws a mask the cache lacks and counts the miss. Out of line: a frame
// mostly draws its glyphs from the cache, and a build that keeps its drawing
// in fast memory keeps the lookup without this.
#[inline(never)]
fn drawn_mask(
    key: GlyphMaskKey,
    typeface: &Typeface,
    (rasterizer, misses): (&mut Rasterizer, &mut u64),
) -> Option<GlyphMask> {
    *misses += 1;
    rasterize_glyph(typeface, key.glyph(), key.size(), key.raster(), rasterizer)
}

fn usize_of(value: u32) -> usize {
    usize::try_from(value).unwrap_or(0)
}

fn f32_of(value: i32) -> f32 {
    f32::from(i16::try_from(value).unwrap_or(i16::MAX))
}
