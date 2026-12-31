use std::{ops::Range, sync::Arc};

#[cfg(all(
    feature = "whole-advances",
    not(any(target_arch = "wasm32", target_os = "espidf"))
))]
use crate::shaped_glyphs::BreakBefore;
use crate::{
    glyph_id::GlyphId,
    index_range::widen,
    shaped_glyphs::{GlyphOffset, ShapedGlyph, ShapedGlyphs},
};

// Inline capacity for short runs (short labels or numbers) so they stay
// inside `Arc<LayoutBody>` with no second `Arc<[PackedGlyph]>` allocation.
pub(crate) const INLINE_GLYPHS: usize = 6;

// A layout's glyphs when at least one glyph draws off its pen.
#[derive(Clone, Debug)]
pub(crate) struct OffsetGlyphs {
    glyphs: Glyphs,
    offsets: Arc<[GlyphOffset]>,
}

// A layout's glyphs: inline in 32 B for up to 6 short-cluster glyphs, or in
// eight bytes each when every one fits `PackedGlyph`.
#[derive(Clone, Debug)]
pub(crate) enum Glyphs {
    Inline {
        glyphs: [CompactGlyph; INLINE_GLYPHS],
        clusters: [u8; INLINE_GLYPHS],
        len: u8,
    },
    // The first `len` glyphs of `room`, which holds more when the layout
    // took the room of more glyphs, as a counter's number one digit shorter.
    Packed {
        room: Arc<[PackedGlyph]>,
        len: u32,
    },
    Full(Arc<[ShapedGlyph]>),
}

impl Glyphs {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Inline { len, .. } => usize::from(*len),
            Self::Packed { len, .. } => widen(*len),
            Self::Full(glyphs) => glyphs.len(),
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn all(&self) -> RunGlyphs<'_> {
        match self {
            Self::Inline {
                glyphs,
                clusters,
                len,
            } => {
                let len = usize::from(*len);
                RunGlyphs::Inline {
                    glyphs: &glyphs[..len],
                    clusters: &clusters[..len],
                }
            }
            Self::Packed { room, len } => RunGlyphs::Packed(&room[..widen(*len)]),
            Self::Full(glyphs) => RunGlyphs::Full(glyphs),
        }
    }
}

// The glyphs of a layout, with where the first draw from the pen when any
// draws off it, as `ShapedGlyphs` holds them; the copies of a layout and a
// relayout that adds no glyphs share them.
#[derive(Clone, Debug)]
pub(crate) enum LaidGlyphs {
    Plain(Glyphs),
    WithOffsets(Arc<OffsetGlyphs>),
}

const _: () = assert!(
    size_of::<LaidGlyphs>() <= 32,
    "LaidGlyphs stays at most 32 B"
);

impl Default for LaidGlyphs {
    fn default() -> Self {
        Self::Plain(Glyphs::Inline {
            glyphs: [CompactGlyph::ZERO; INLINE_GLYPHS],
            clusters: [0; INLINE_GLYPHS],
            len: 0,
        })
    }
}

impl PartialEq for LaidGlyphs {
    fn eq(&self, other: &Self) -> bool {
        self.all() == other.all() && self.offsets_slice() == other.offsets_slice()
    }
}

// Whether glyphs `count` long take a room `room` long: one as long, or one
// at most twice as long, so a short text keeps no long text's room.
fn takes_room(room: usize, count: usize) -> bool {
    count <= room && room <= count.saturating_mul(2)
}

// The bits of a shaped glyph's id with its signed advance in the 15 that an id
// of 16 bits leaves free under the top one, stored without the cluster so up to
// 6 short-cluster glyphs fit in 32 B.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CompactGlyph(u32);

impl CompactGlyph {
    pub(crate) const ZERO: Self = Self(0);
    const ADVANCE_BITS: u32 = 0x7FFF << 16;

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) const fn advance_overflow_bits(advance: i32) -> u32 {
        advance.cast_unsigned().wrapping_add(1 << 14)
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn pack_plain_bits(id: u16, advance: i32, unsafe_flag: u32) -> Self {
        Self(u32::from(id) | unsafe_flag | ((advance.cast_unsigned() << 16) & Self::ADVANCE_BITS))
    }

    #[cfg(all(
        feature = "whole-advances",
        not(any(target_arch = "wasm32", target_os = "espidf"))
    ))]
    #[inline]
    pub(crate) fn try_pack_plain(id: u16, advance: i32, before: BreakBefore) -> Option<Self> {
        if Self::advance_overflow_bits(advance) >> 15 != 0 {
            return None;
        }
        let flag = match before {
            BreakBefore::Safe => 0,
            BreakBefore::Unsafe => 1 << 31,
        };
        Some(Self::pack_plain_bits(id, advance, flag))
    }

    #[inline]
    pub(crate) fn id(self) -> GlyphId {
        GlyphId(self.0 & 0xFFFF)
    }

    #[inline]
    pub(crate) fn advance_units(self) -> i32 {
        (self.0 << 1).cast_signed() >> 17
    }

    #[inline]
    fn pack(glyph: &ShapedGlyph) -> Self {
        Self(glyph.id_bits() | (glyph.advance.cast_unsigned() << 16) & Self::ADVANCE_BITS)
    }

    #[inline]
    fn unpack(self, cluster: u32) -> ShapedGlyph {
        let id_bits = self.0 & !Self::ADVANCE_BITS;
        ShapedGlyph::of_bits(id_bits, cluster, self.advance_units())
    }
}

// The bits that glyphs set in their ids and in their advances, moved up so none
// that fits is negative. One test after the last glyph tells whether all fit,
// so the compiler packs several at once.
#[derive(Clone, Copy, Default)]
struct BitsInUse {
    ids: u32,
    advances: u32,
}

impl BitsInUse {
    #[inline]
    fn add(&mut self, glyph: &ShapedGlyph) {
        self.ids |= glyph.id_bits();
        self.advances |= glyph.advance.cast_unsigned().wrapping_add(1 << 14);
    }

    // Whether each glyph has an id of 16 bits and an advance of 15, as
    // `CompactGlyph` holds them.
    #[inline]
    fn fit(self) -> bool {
        self.ids & CompactGlyph::ADVANCE_BITS == 0 && self.advances >> 15 == 0
    }
}

// A glyph whose id fits 16 bits and whose advance fits 15, with a full 32-bit cluster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PackedGlyph {
    compact: CompactGlyph,
    cluster: u32,
}

impl PackedGlyph {
    #[inline]
    pub(crate) fn id(self) -> GlyphId {
        self.compact.id()
    }

    #[inline]
    pub(crate) fn advance_units(self) -> i32 {
        self.compact.advance_units()
    }

    #[inline]
    pub(crate) fn cluster(self) -> u32 {
        self.cluster
    }

    fn text_offset(self) -> usize {
        usize::try_from(self.cluster).unwrap_or(usize::MAX)
    }

    #[inline]
    fn pack(glyph: &ShapedGlyph) -> Self {
        Self {
            compact: CompactGlyph::pack(glyph),
            cluster: glyph.cluster,
        }
    }

    fn unpack(self) -> ShapedGlyph {
        self.compact.unpack(self.cluster)
    }
}

// Some of a layout's glyphs, as it keeps them.
#[derive(Clone, Copy)]
pub(crate) enum RunGlyphs<'a> {
    Inline {
        glyphs: &'a [CompactGlyph],
        clusters: &'a [u8],
    },
    Packed(&'a [PackedGlyph]),
    Full(&'a [ShapedGlyph]),
}

impl PartialEq for RunGlyphs<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (
                Self::Inline {
                    glyphs: a,
                    clusters: ac,
                },
                Self::Inline {
                    glyphs: b,
                    clusters: bc,
                },
            ) => a == b && ac == bc,
            (Self::Packed(a), Self::Packed(b)) => a == b,
            (Self::Full(a), Self::Full(b)) => a == b,
            _ => self.len() == other.len() && self.iter().eq(other.iter()),
        }
    }
}

impl<'a> RunGlyphs<'a> {
    pub(crate) fn len(self) -> usize {
        match self {
            Self::Inline { glyphs, .. } => glyphs.len(),
            Self::Packed(glyphs) => glyphs.len(),
            Self::Full(glyphs) => glyphs.len(),
        }
    }

    pub(crate) fn get(self, index: usize) -> Option<ShapedGlyph> {
        match self {
            Self::Inline { glyphs, clusters } => glyphs
                .get(index)
                .zip(clusters.get(index))
                .map(|(glyph, &cluster)| glyph.unpack(u32::from(cluster))),
            Self::Packed(glyphs) => glyphs.get(index).map(|glyph| glyph.unpack()),
            Self::Full(glyphs) => glyphs.get(index).copied(),
        }
    }

    pub(crate) fn iter(self) -> impl Iterator<Item = ShapedGlyph> + 'a {
        (0..self.len()).filter_map(move |index| self.get(index))
    }

    pub(crate) fn matches_visual(self, other: Self, cluster_shift: i64) -> bool {
        if cluster_shift == 0 {
            return self == other;
        }
        let (Self::Packed(a), Self::Packed(b)) = (self, other) else {
            return false;
        };
        a.len() == b.len()
            && a.iter().zip(b).all(|(x, y)| {
                ((x.compact.0 ^ y.compact.0) & 0x7FFF_FFFF) == 0
                    && i64::from(x.cluster) - i64::from(y.cluster) == cluster_shift
            })
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn slice(self, range: Range<usize>) -> Self {
        match self {
            Self::Inline { glyphs, clusters } => Self::Inline {
                glyphs: &glyphs[range.clone()],
                clusters: &clusters[range],
            },
            Self::Packed(glyphs) => Self::Packed(&glyphs[range]),
            Self::Full(glyphs) => Self::Full(&glyphs[range]),
        }
    }

    // Pull iterator over compact glyph runs left to right without offsets or
    // extra spacing; `None` for `Full` storage so callers fall back to `positions()`.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn plain_glyphs(self, pen: f32, scale: f32) -> Option<PlainRunGlyphs<'a>> {
        let storage = match self {
            Self::Inline { glyphs, clusters } => {
                let len = glyphs.len().min(clusters.len());
                PlainStorage::Inline {
                    glyphs: &glyphs[..len],
                    clusters: &clusters[..len],
                    index: 0,
                }
            }
            Self::Packed(glyphs) => PlainStorage::Packed(glyphs.iter()),
            Self::Full(_) => return None,
        };
        Some(PlainRunGlyphs {
            storage,
            pen: PlainPen::new(pen, scale),
        })
    }
}

enum PlainStorage<'a> {
    Inline {
        glyphs: &'a [CompactGlyph],
        clusters: &'a [u8],
        index: usize,
    },
    Packed(std::slice::Iter<'a, PackedGlyph>),
}

/// Pulls `(GlyphId, x)` pairs left to right across a plain glyph run with no
/// per-glyph positioning offsets or extra spacing.
pub struct PlainRunGlyphs<'a> {
    storage: PlainStorage<'a>,
    pen: PlainPen,
}

impl PlainRunGlyphs<'_> {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn next_with_cluster(&mut self) -> Option<(GlyphId, f32, u32)> {
        let (id, advance, cluster) = match &mut self.storage {
            PlainStorage::Inline {
                glyphs,
                clusters,
                index,
            } => {
                let at = *index;
                if at >= glyphs.len() {
                    return None;
                }
                *index = at + 1;
                let glyph = glyphs[at];
                (glyph.id(), glyph.advance_units(), u32::from(clusters[at]))
            }
            PlainStorage::Packed(iter) => {
                let glyph = *iter.next()?;
                (glyph.id(), glyph.advance_units(), glyph.cluster())
            }
        };
        Some((id, self.pen.step(advance, cluster), cluster))
    }
}

impl Iterator for PlainRunGlyphs<'_> {
    type Item = (GlyphId, f32);

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn next(&mut self) -> Option<Self::Item> {
        let (id, x, _) = self.next_with_cluster()?;
        Some((id, x))
    }
}

// The pen along a run without offsets or spacing.
struct PlainPen {
    // Where the current cluster starts.
    x: f32,
    // Pixels per design unit.
    scale: f32,
    // Width accumulated in the current cluster (0.0 before the first glyph).
    width: f32,
    // Next glyph x inside a multi-glyph cluster (valid when bit 0 of `prev` is 1).
    next: f32,
    // `(cluster << 1) | multi_glyph_flag`; `u64::MAX` before the first glyph
    // (`u64::MAX >> 1` exceeds every `u32` cluster).
    prev: u64,
}

impl PlainPen {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn new(pen: f32, scale: f32) -> Self {
        Self {
            x: pen,
            scale,
            width: 0.0,
            next: pen,
            prev: u64::MAX,
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn step(&mut self, advance_units: i32, cluster: u32) -> f32 {
        let step = (advance_units as f32) * self.scale;
        let key = u64::from(cluster);
        if (self.prev >> 1) != key {
            self.x += self.width;
            self.width = step;
            self.prev = key << 1;
            self.x
        } else {
            let at = if (self.prev & 1) == 0 {
                self.prev |= 1;
                self.x + self.width
            } else {
                self.next
            };
            self.next = at + step;
            self.width += step;
            at
        }
    }
}

impl LaidGlyphs {
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn from_inline(
        glyphs: [CompactGlyph; INLINE_GLYPHS],
        clusters: [u8; INLINE_GLYPHS],
        len: u8,
    ) -> Self {
        Self::Plain(Glyphs::Inline {
            glyphs,
            clusters,
            len,
        })
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn is_packed(&self) -> bool {
        matches!(self, Self::Plain(Glyphs::Packed { .. }))
    }

    fn try_inline(shaped: &ShapedGlyphs) -> Option<Glyphs> {
        let len = u8::try_from(shaped.len()).ok()?;
        if shaped.len() > INLINE_GLYPHS {
            return None;
        }
        let mut glyphs = [CompactGlyph::ZERO; INLINE_GLYPHS];
        let mut clusters = [0u8; INLINE_GLYPHS];
        let mut bits = BitsInUse::default();
        for ((slot, cluster_slot), glyph) in glyphs
            .iter_mut()
            .zip(clusters.iter_mut())
            .zip(shaped.iter())
        {
            let Ok(cluster) = u8::try_from(glyph.cluster) else {
                return None;
            };
            bits.add(glyph);
            *slot = CompactGlyph::pack(glyph);
            *cluster_slot = cluster;
        }
        bits.fit().then_some(Glyphs::Inline {
            glyphs,
            clusters,
            len,
        })
    }

    // Keeps `shaped`, in eight bytes a glyph when every one fits them.
    // One pass packs the glyphs and checks them: glyphs too wide for eight
    // bytes, which few fonts have, leave the packed room for storage of
    // their own.
    fn from_glyphs(glyphs: Glyphs, offsets: Option<Arc<[GlyphOffset]>>) -> Self {
        match offsets {
            Some(offsets) => Self::WithOffsets(Arc::new(OffsetGlyphs { glyphs, offsets })),
            None => Self::Plain(glyphs),
        }
    }

    pub(crate) fn new(shaped: &ShapedGlyphs) -> Self {
        let offsets = shaped.offsets();
        let offsets = offsets
            .iter()
            .any(|offset| *offset != GlyphOffset::default())
            .then(|| Arc::from(offsets));
        if let Some(glyphs) = Self::try_inline(shaped) {
            return Self::from_glyphs(glyphs, offsets);
        }
        let mut bits = BitsInUse::default();
        // Collected from an iterator of known length, in one allocation.
        let room: Arc<[PackedGlyph]> = shaped
            .iter()
            .map(|glyph| {
                bits.add(glyph);
                PackedGlyph::pack(glyph)
            })
            .collect();
        let glyphs = match u32::try_from(shaped.len()) {
            Ok(len) if bits.fit() => Glyphs::Packed { room, len },
            _ => Glyphs::Full(Arc::from(&shaped[..])),
        };
        Self::from_glyphs(glyphs, offsets)
    }

    // Keeps `shaped` in the room of `spare` when nothing else holds that,
    // the room takes the glyphs and every glyph packs and draws at its pen,
    // as a counter's text keeps its room from one number to the next.
    pub(crate) fn new_in(shaped: &ShapedGlyphs, spare: Self) -> Self {
        let zero_offsets = shaped
            .offsets()
            .iter()
            .all(|offset| *offset == GlyphOffset::default());
        if zero_offsets && let Some(glyphs) = Self::try_inline(shaped) {
            return Self::from_glyphs(glyphs, None);
        }
        if let Self::Plain(Glyphs::Packed { mut room, .. }) = spare
            && takes_room(room.len(), shaped.len())
            && let Ok(len) = u32::try_from(shaped.len())
            && zero_offsets
            && let Some(slots) = Arc::get_mut(&mut room)
        {
            // One pass packs the glyphs and checks them: glyphs that do not
            // all fit leave the room, which costs no allocation, for new
            // storage of their own.
            let mut bits = BitsInUse::default();
            for (slot, glyph) in slots[..shaped.len()].iter_mut().zip(shaped.iter()) {
                bits.add(glyph);
                *slot = PackedGlyph::pack(glyph);
            }
            if bits.fit() {
                return Self::Plain(Glyphs::Packed { room, len });
            }
        }
        Self::new(shaped)
    }

    #[inline]
    fn glyphs(&self) -> &Glyphs {
        match self {
            Self::Plain(glyphs) => glyphs,
            Self::WithOffsets(offset_glyphs) => &offset_glyphs.glyphs,
        }
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.glyphs().len()
    }

    // The glyphs of `range`.
    #[inline]
    pub(crate) fn run(&self, range: Range<usize>) -> RunGlyphs<'_> {
        self.all().slice(range)
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn all(&self) -> RunGlyphs<'_> {
        self.glyphs().all()
    }

    #[inline]
    fn offsets_slice(&self) -> Option<&[GlyphOffset]> {
        match self {
            Self::WithOffsets(offset_glyphs) => Some(&offset_glyphs.offsets),
            Self::Plain(_) => None,
        }
    }

    // Whether a glyph draws off its pen.
    pub(crate) fn has_offsets(&self) -> bool {
        matches!(self, Self::WithOffsets(_))
    }

    // Where the first glyphs of `range` draw from the pen, when any glyph
    // draws off it; the glyphs past them draw at the pen.
    pub(crate) fn offsets(&self, range: Range<usize>) -> Option<&[GlyphOffset]> {
        self.offsets_slice().map(|offsets| {
            let len = offsets.len();
            &offsets[range.start.min(len)..range.end.min(len)]
        })
    }

    // Appends to `out` those of the glyphs of `range`, from its start,
    // whose clusters fall in `text`, and returns where the rest start.
    pub(crate) fn take(
        &self,
        range: Range<usize>,
        text: &Range<usize>,
        out: &mut ShapedGlyphs,
    ) -> usize {
        let start = range.start;
        // Read in place, so each glyph is unpacked only to be appended.
        let taken = match self.run(range) {
            RunGlyphs::Inline { clusters, .. } => clusters
                .iter()
                .take_while(|&&cluster| text.contains(&usize::from(cluster)))
                .count(),
            RunGlyphs::Packed(glyphs) => glyphs
                .iter()
                .take_while(|glyph| text.contains(&glyph.text_offset()))
                .count(),
            RunGlyphs::Full(glyphs) => glyphs
                .iter()
                .take_while(|glyph| text.contains(&glyph.text_offset()))
                .count(),
        };
        let end = start + taken;
        let offsets = self.offsets(start..end).unwrap_or_default();
        match self.run(start..end) {
            RunGlyphs::Inline { glyphs, clusters } => {
                out.extend(
                    glyphs
                        .iter()
                        .zip(clusters.iter())
                        .map(|(glyph, &cluster)| glyph.unpack(u32::from(cluster))),
                    offsets,
                );
            }
            RunGlyphs::Packed(glyphs) => {
                out.extend(glyphs.iter().map(|glyph| glyph.unpack()), offsets);
            }
            RunGlyphs::Full(glyphs) => out.extend_from_slice(glyphs, offsets),
        }
        end
    }
}
