use std::{ops::Range, sync::Arc};

use crate::{
    glyph_id::GlyphId,
    index_range::widen,
    shaped_glyphs::{BreakBefore, GlyphOffset, ShapedGlyph, ShapedGlyphs},
};

// Inline capacity for short runs (short labels or numbers) so they stay
// inside `Arc<LayoutBody>` with no second `Arc<[PackedGlyph]>` allocation.
const INLINE_GLYPHS: usize = 6;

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
    fn len(&self) -> usize {
        match self {
            Self::Inline { len, .. } => usize::from(*len),
            Self::Packed { len, .. } => widen(*len),
            Self::Full(glyphs) => glyphs.len(),
        }
    }

    fn all(&self) -> RunGlyphs<'_> {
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

// A glyph's 16-bit id and 15-bit signed advance (+ 1-bit break-safety flag),
// stored without a 32-bit cluster so up to 6 short-cluster glyphs fit in 32 B.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CompactGlyph {
    id: u16,
    // The advance above the lowest bit, which is set when a line break
    // before the glyph's cluster is unsafe.
    advance: i16,
}

impl CompactGlyph {
    const ZERO: Self = Self { id: 0, advance: 0 };

    #[inline]
    pub(crate) fn id(self) -> GlyphId {
        GlyphId(u32::from(self.id))
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn advance_units(self) -> i32 {
        i32::from(self.advance >> 1)
    }

    // Whether `glyph`'s id fits 16 bits and its advance 15. No branch, so a
    // layout's glyphs are checked in one pass.
    fn fits(glyph: &ShapedGlyph) -> bool {
        let advance = glyph.advance.cast_unsigned();
        (glyph.id().0 >> 16 == 0) & (advance.wrapping_add(1 << 14) >> 15 == 0)
    }

    fn pack(glyph: &ShapedGlyph) -> Self {
        let advance = glyph.advance.cast_unsigned();
        Self {
            id: u16::try_from(glyph.id().0 & 0xFFFF).unwrap_or(0),
            advance: (u16::try_from(advance & 0x7FFF).unwrap_or(0) << 1).cast_signed()
                | i16::from(glyph.unsafe_to_break()),
        }
    }

    fn unpack(self, cluster: u32) -> ShapedGlyph {
        let before = if self.advance & 1 == 0 {
            BreakBefore::Safe
        } else {
            BreakBefore::Unsafe
        };
        ShapedGlyph::new(
            GlyphId(u32::from(self.id)),
            cluster,
            i32::from(self.advance >> 1),
            before,
        )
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

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn advance_units(self) -> i32 {
        self.compact.advance_units()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn cluster(self) -> u32 {
        self.cluster
    }

    fn text_offset(self) -> usize {
        usize::try_from(self.cluster).unwrap_or(usize::MAX)
    }

    fn fits(glyph: &ShapedGlyph) -> bool {
        CompactGlyph::fits(glyph)
    }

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
}

impl LaidGlyphs {
    fn try_inline(shaped: &ShapedGlyphs) -> Option<Glyphs> {
        let len = u8::try_from(shaped.len()).ok()?;
        if shaped.len() > INLINE_GLYPHS {
            return None;
        }
        let mut glyphs = [CompactGlyph::ZERO; INLINE_GLYPHS];
        let mut clusters = [0u8; INLINE_GLYPHS];
        let mut fits = true;
        for ((slot, cluster_slot), glyph) in glyphs
            .iter_mut()
            .zip(clusters.iter_mut())
            .zip(shaped.iter())
        {
            let Ok(cluster) = u8::try_from(glyph.cluster) else {
                return None;
            };
            fits &= CompactGlyph::fits(glyph);
            *slot = CompactGlyph::pack(glyph);
            *cluster_slot = cluster;
        }
        fits.then_some(Glyphs::Inline {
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
        let mut fits = true;
        // Collected from an iterator of known length, in one allocation.
        let room: Arc<[PackedGlyph]> = shaped
            .iter()
            .map(|glyph| {
                fits &= PackedGlyph::fits(glyph);
                PackedGlyph::pack(glyph)
            })
            .collect();
        let glyphs = match u32::try_from(shaped.len()) {
            Ok(len) if fits => Glyphs::Packed { room, len },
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
            let mut fits = true;
            for (slot, glyph) in slots[..shaped.len()].iter_mut().zip(shaped.iter()) {
                fits &= PackedGlyph::fits(glyph);
                *slot = PackedGlyph::pack(glyph);
            }
            if fits {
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
    pub(crate) fn run(&self, range: Range<usize>) -> RunGlyphs<'_> {
        self.all().slice(range)
    }

    fn all(&self) -> RunGlyphs<'_> {
        self.glyphs().all()
    }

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
