// The characters a font maps to glyphs, as a two-level bitmap.

use std::ops::RangeInclusive;

use harfrust::font::Font;
use read_fonts::{
    TableProvider,
    tables::cmap::{Cmap4, Cmap12, CmapSubtable},
    types::GlyphId,
};

// One bit per code point in pages of 256. `pages[0]` is the empty page, which
// every page of code points the font lacks shares; `index` holds a page number
// for each 256 code points up to the font's highest one, so a lookup is two
// loads and a bit test.
pub(crate) struct Coverage {
    index: Box<[u16]>,
    pages: Box<[[u64; 4]]>,
}

impl Coverage {
    // The characters `font` maps, read from the ranges its `cmap` lists.
    pub(crate) fn of(font: &Font) -> Self {
        let mut pages = Pages::new();
        if pages.add_ranges(font).is_none() {
            for (codepoint, glyph) in font.charmap().unicodes() {
                if glyph != GlyphId::NOTDEF {
                    pages.insert(codepoint, codepoint);
                }
            }
        }
        pages.gathered()
    }

    // The code points of `ranges`.
    pub(crate) fn of_ranges(ranges: impl Iterator<Item = RangeInclusive<u32>>) -> Self {
        let mut pages = Pages::new();
        for range in ranges {
            pages.insert(*range.start(), *range.end());
        }
        pages.gathered()
    }

    // The ASCII characters the font maps, bit `n` for code point `n`.
    pub(crate) fn ascii(&self) -> u128 {
        self.index.first().map_or(0, |&page| {
            let [low, high, ..] = self.pages[usize::from(page)];
            u128::from(low) | u128::from(high) << 64
        })
    }

    pub(crate) fn contains(&self, ch: char) -> bool {
        let Ok(codepoint) = usize::try_from(u32::from(ch)) else {
            return false;
        };
        self.index.get(codepoint >> 8).is_some_and(|&page| {
            self.pages[usize::from(page)][(codepoint >> 6) & 3] >> (codepoint & 63) & 1 != 0
        })
    }
}

// A coverage being gathered.
struct Pages {
    index: Vec<u16>,
    pages: Vec<[u64; 4]>,
}

impl Pages {
    fn new() -> Self {
        Self {
            index: Vec::new(),
            pages: vec![[0; 4]],
        }
    }

    fn gathered(self) -> Coverage {
        Coverage {
            index: self.index.into_boxed_slice(),
            pages: self.pages.into_boxed_slice(),
        }
    }

    // Adds the characters `font` maps from the `cmap` subtable its charmap
    // reads, when that lists them in ranges; `None`, adding nothing, for a
    // font whose characters only its charmap tells.
    fn add_ranges(&mut self, font: &Font) -> Option<()> {
        let tables = font.tables();
        if tables.dmap().is_ok() {
            return None;
        }
        let cmap = tables.cmap().ok()?;
        let (_, record, subtable) = cmap.best_subtable()?;
        if record.is_symbol() || record.is_mac_roman() {
            return None;
        }
        match subtable {
            CmapSubtable::Format4(segments) => self.add_segments(&segments),
            CmapSubtable::Format12(groups) => self.add_groups(&groups, font.num_glyphs()),
            _ => return None,
        }
        Some(())
    }

    // Adds the characters the segments of a `cmap` of the basic plane map:
    // each segment moves its characters by one distance to their glyphs, or
    // lists a glyph for each.
    fn add_segments(&mut self, cmap: &Cmap4<'_>) {
        let offsets = cmap.id_range_offsets();
        let glyphs = cmap.glyph_id_array();
        let segments = cmap
            .start_code()
            .iter()
            .zip(cmap.end_code())
            .zip(cmap.id_delta())
            .zip(offsets);
        // Where the segments before end.
        let mut after = 0;
        for (index, (((start, end), delta), offset)) in segments.enumerate() {
            let (start, end) = (u32::from(start.get()), u32::from(end.get()));
            let (first, delta) = (start.max(after), delta.get().cast_unsigned());
            after = after.max(end + 1);
            // The character the distance alone moves to glyph 0.
            let mut lacks = u32::from(delta.wrapping_neg());
            let offset = usize::from(offset.get() / 2);
            if offset != 0 {
                // The glyphs listed, counted from the segment's own offset.
                let listed = |codepoint: u32| {
                    let at = usize::try_from(codepoint - start).ok()?;
                    let glyph = glyphs.get((offset + at).checked_sub(offsets.len() - index)?)?;
                    let glyph = glyph.get();
                    (glyph != 0 && glyph.wrapping_add(delta) != 0).then_some(())
                };
                let mut from = first;
                for codepoint in first..=end {
                    if listed(codepoint).is_none() {
                        self.insert_up_to(from, codepoint);
                        from = codepoint + 1;
                    }
                }
                self.insert_up_to(from, end + 1);
                continue;
            }
            if !(first..=end).contains(&lacks) {
                lacks = end + 1;
            }
            self.insert_up_to(first, lacks);
            self.insert_up_to(lacks + 1, end + 1);
        }
    }

    // Adds the characters the groups of a `cmap` map: the glyphs of a group
    // follow one another as its characters do, up to the last of the font's
    // `count` glyphs.
    fn add_groups(&mut self, cmap: &Cmap12<'_>, count: u32) {
        // Where the groups before end.
        let mut after = 0;
        for group in cmap.groups() {
            let (start, glyph) = (group.start_char_code(), group.start_glyph_id());
            let end = group
                .end_char_code()
                .min(u32::from(char::MAX))
                .saturating_add(1)
                .min(start.saturating_add(count.saturating_sub(glyph)));
            // A group that starts at glyph 0 maps its first character to it.
            let start = if glyph == 0 {
                start.saturating_add(1)
            } else {
                start
            };
            self.insert_up_to(start.max(after), end);
            after = after.max(end);
        }
    }

    // Adds the characters from `start` up to but not including `end`.
    fn insert_up_to(&mut self, start: u32, end: u32) {
        if start < end {
            self.insert(start, end - 1);
        }
    }

    // Adds the characters from `first` to `last`, a word at a time.
    fn insert(&mut self, first: u32, last: u32) {
        let mut at = first;
        while at <= last {
            let end = last.min(at | 63);
            let bits = (u64::MAX << (at & 63)) & (u64::MAX >> (63 - (end & 63)));
            if let Some(word) = self.word(at) {
                *word |= bits;
            }
            at = end + 1;
        }
    }

    // The word of `codepoint`, in a page made for the font's first character
    // there.
    fn word(&mut self, codepoint: u32) -> Option<&mut u64> {
        let codepoint = usize::try_from(codepoint).ok()?;
        let page = codepoint >> 8;
        if self.index.len() <= page {
            self.index.resize(page + 1, 0);
        }
        if self.index[page] == 0 {
            self.index[page] = u16::try_from(self.pages.len()).ok()?;
            self.pages.push([0; 4]);
        }
        let page = self.pages.get_mut(usize::from(self.index[page]))?;
        Some(&mut page[(codepoint >> 6) & 3])
    }
}
