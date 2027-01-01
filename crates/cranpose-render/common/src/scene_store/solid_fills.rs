// Compact 16-byte representation for origin-aligned solid-color rect and
// uniform rounded-rect backgrounds, avoiding ShapeRecorder chunks on the common
// case while keeping full bit-for-bit parity with ShapeChunks.

use std::{hash::Hasher, num::NonZeroU32};

use cranpose_ui_graphics::{Brush, Color, CornerRadii, DrawPrimitive, FxHasher, Rect};

const PLAIN_RECT_RADIUS: f32 = -1.0;

/// Compact 16-byte solid background fill stored directly in a [`super::SceneStore`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidFill {
    width: f32,
    height: f32,
    // `>= 0.0` for uniform `CornerRadii::uniform(radius)`, `< 0.0` for plain `Rect`.
    radius: f32,
    // Little-endian `[r, g, b, a]` bytes. Transparent fills (`a == 0`) are never
    // stored here, guaranteeing `rgba8 != 0` so `Option<SolidFill>` stays 16 B.
    rgba8: NonZeroU32,
}

const _: () = assert!(size_of::<SolidFill>() == 16, "SolidFill stays 16 B");
const _: () = assert!(
    size_of::<Option<SolidFill>>() == 16,
    "Option<SolidFill> stays niche-packed at 16 B"
);

#[inline]
fn exact_u8_rgba(Color(r, g, b, a): Color) -> Option<NonZeroU32> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "f32-to-u8 saturates; round-trip bit comparison rejects out-of-range, -0.0, NaN, and non-8-bit values"
    )]
    let bytes = [
        (r * 255.0 + 0.5) as u8,
        (g * 255.0 + 0.5) as u8,
        (b * 255.0 + 0.5) as u8,
        (a * 255.0 + 0.5) as u8,
    ];
    let diff = ((f32::from(bytes[0]) / 255.0).to_bits() ^ r.to_bits())
        | ((f32::from(bytes[1]) / 255.0).to_bits() ^ g.to_bits())
        | ((f32::from(bytes[2]) / 255.0).to_bits() ^ b.to_bits())
        | ((f32::from(bytes[3]) / 255.0).to_bits() ^ a.to_bits());
    if diff != 0 || bytes[3] == 0 {
        return None;
    }
    NonZeroU32::new(u32::from_le_bytes(bytes))
}

fn pack_uniform_radius(radii: Option<CornerRadii>) -> Option<f32> {
    match radii {
        None => Some(PLAIN_RECT_RADIUS),
        Some(radii) => {
            let r = radii.top_left;
            let bits = r.to_bits();
            let same = (radii.top_right.to_bits() ^ bits)
                | (radii.bottom_right.to_bits() ^ bits)
                | (radii.bottom_left.to_bits() ^ bits);
            (r.is_finite() && r >= 0.0 && bits != (-0.0_f32).to_bits() && same == 0).then_some(r)
        }
    }
}

// A hash of a background's shape: its rect, its corners when they are round,
// and its color. Shared by `SolidFill::print` and `ShapeChunks` background
// recording so both representations produce identical prints.
pub(crate) fn background_print(
    (rect, radii): (Rect, Option<CornerRadii>),
    Color(red, green, blue, alpha): Color,
) -> u64 {
    let pair = |a: f32, b: f32| u64::from(a.to_bits()) << 32 | u64::from(b.to_bits());
    let mut print = FxHasher::default();
    for word in [
        pair(rect.x, rect.y),
        pair(rect.width, rect.height),
        pair(red, green),
        pair(blue, alpha),
    ] {
        print.write_u64(word);
    }
    if let Some(radii) = radii {
        print.write_u64(pair(radii.top_left, radii.top_right));
        print.write_u64(pair(radii.bottom_right, radii.bottom_left));
    }
    print.finish()
}

impl SolidFill {
    pub(crate) fn try_pack(rect: Rect, radii: Option<CornerRadii>, color: Color) -> Option<Self> {
        if (rect.x.to_bits() | rect.y.to_bits()) != 0
            || !(rect.width.is_finite() && rect.height.is_finite())
        {
            return None;
        }
        let radius = pack_uniform_radius(radii)?;
        let rgba8 = exact_u8_rgba(color)?;
        Some(Self {
            width: rect.width,
            height: rect.height,
            radius,
            rgba8,
        })
    }

    #[inline]
    pub(crate) fn same_bits(self, other: Self) -> bool {
        self.width.to_bits() == other.width.to_bits()
            && self.height.to_bits() == other.height.to_bits()
            && self.radius.to_bits() == other.radius.to_bits()
            && self.rgba8 == other.rgba8
    }

    /// Width of the fill rectangle in logical pixels.
    #[inline]
    pub fn width(self) -> f32 {
        self.width
    }

    /// Height of the fill rectangle in logical pixels.
    #[inline]
    pub fn height(self) -> f32 {
        self.height
    }

    /// Local rectangle covered by this fill, rooted at `(0, 0)`.
    #[inline]
    pub fn rect(self) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            width: self.width,
            height: self.height,
        }
    }

    /// Uniform corner radii, or `None` for a sharp rectangle.
    #[inline]
    pub fn radii(self) -> Option<CornerRadii> {
        (self.radius >= 0.0).then(|| CornerRadii::uniform(self.radius))
    }

    /// Uniform corner radius, or `None` for a sharp rectangle.
    #[inline]
    pub fn radius(self) -> Option<f32> {
        (self.radius >= 0.0).then_some(self.radius)
    }

    /// Solid fill color.
    #[inline]
    pub fn color(self) -> Color {
        let [r, g, b, a] = self.rgba8.get().to_le_bytes();
        Color::from_rgba_u8(r, g, b, a)
    }

    /// Raw 8-bit RGBA channels.
    #[inline]
    pub fn rgba_u8(self) -> [u8; 4] {
        self.rgba8.get().to_le_bytes()
    }

    /// Whether the fill color has full opacity (`alpha == 1.0`).
    #[inline]
    pub fn is_opaque(self) -> bool {
        (self.rgba8.get() >> 24) == 255
    }

    /// Hash matching the chunk-recorded print of the same background shape.
    pub fn print(self) -> u64 {
        background_print((self.rect(), self.radii()), self.color())
    }

    /// The exact draw primitive this fill represents.
    pub fn primitive(self) -> DrawPrimitive {
        let rect = self.rect();
        let brush = Brush::Solid(self.color());
        match self.radii() {
            Some(radii) => DrawPrimitive::RoundRect {
                rect,
                brush,
                radii,
                stroke: None,
            },
            None => DrawPrimitive::Rect {
                rect,
                brush,
                stroke: None,
            },
        }
    }
}

#[expect(clippy::multiple_inherent_impl, reason = "one file per concern")]
impl super::SceneStore {
    #[inline(never)]
    pub(crate) fn add_background_shapes(
        &mut self,
        (rect, radii): (Rect, Option<CornerRadii>),
        color: Color,
    ) -> (super::Item, Option<Rect>) {
        if let Some(fill) = SolidFill::try_pack(rect, radii, color) {
            let index = self.solid_fills.insert(fill);
            return (super::Item::solid_fill(index), Some(fill.rect()));
        }
        let print = background_print((rect, radii), color);
        self.add_chunked_background(print, rect, radii, color)
    }

    // Updates a reused background shape item in place when possible, or seamlessly
    // transitions between compact `SolidFill` and chunk-backed `ShapeRun`.
    pub(crate) fn update_background_shapes(
        &mut self,
        record_id: cranpose_core::RecordId,
        item: super::Item,
        rect: Rect,
        radii: Option<CornerRadii>,
        color: Color,
    ) -> super::Item {
        if item.is_solid_fill() {
            if let Some(fill) = SolidFill::try_pack(rect, radii, color) {
                let index = item.index();
                if !self.solid_fills[index].same_bits(fill) {
                    self.prepare_own_redraw(record_id);
                    self.solid_fills[index] = fill;
                }
                return item;
            }
            self.prepare_own_redraw(record_id);
            self.solid_fills.remove(item.index());
            return self.add_background_shapes((rect, radii), color).0;
        }
        let print = background_print((rect, radii), color);
        if self.shape_runs[item.index()].print == print {
            return item;
        }
        if let Some(fill) = SolidFill::try_pack(rect, radii, color) {
            self.prepare_own_redraw(record_id);
            self.remove_shape_run(item.index());
            return super::Item::solid_fill(self.solid_fills.insert(fill));
        }
        self.prepare_own_redraw(record_id);
        self.redraw_chunked_background(item.index(), print, rect, radii, color);
        item
    }

    #[cfg(feature = "window-damage")]
    #[inline]
    pub(crate) fn shapes_coverage(&self, item: super::Item) -> Option<Rect> {
        if item.is_solid_fill() {
            Some(self.solid_fills[item.index()].rect())
        } else {
            let run = &self.shape_runs[item.index()];
            self.shape_chunks.draws(run).then_some(run.coverage)
        }
    }

    /// The shapes of a shape item.
    #[inline]
    pub fn shapes(&self, item: super::Item) -> super::ShapeRef<'_> {
        if item.is_solid_fill() {
            super::ShapeRef(super::shape_ref::ShapeRefKind::Solid(
                &self.solid_fills[item.index()],
            ))
        } else {
            super::ShapeRef(super::shape_ref::ShapeRefKind::Chunk {
                run: &self.shape_runs[item.index()],
                chunks: &self.shape_chunks,
            })
        }
    }

    pub(super) fn remove_shape_item(&mut self, item: super::Item) {
        if item.is_solid_fill() {
            self.solid_fills.remove(item.index());
        } else {
            self.remove_shape_run(item.index());
        }
    }

    pub(super) fn shapes_heap_bytes(&self) -> usize {
        self.solid_fills.heap_bytes()
            + self.shape_runs.heap_bytes()
            + self.shape_chunks.heap_bytes()
    }

    pub(super) fn trim_shapes(&mut self) {
        self.solid_fills.trim_growth_slack();
        self.shape_chunks.trim(&mut self.shape_runs);
    }

    pub(super) fn shape_item_count(&self) -> usize {
        self.solid_fills.values().count() + self.shape_runs.values().count()
    }

    pub(super) fn clear_shapes(&mut self) {
        self.solid_fills.clear();
        self.shape_runs.clear();
        self.shape_chunks = super::ShapeChunks::default();
    }
}
