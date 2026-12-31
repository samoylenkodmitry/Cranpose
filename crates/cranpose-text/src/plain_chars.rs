use std::num::NonZeroU64;

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
use crate::{
    laid_glyphs::INLINE_GLYPHS,
    shaper::{ShortAsciiPacker, ShortPackedAscii},
};

// What a plan found for the characters it met, so plain text reads each
// character with one load and each pair of characters with another, for any
// script: per character its glyph, its advance and whether it is plain, direct
// mapped by the character's low bits, so a script block of up to `SLOTS`
// characters fills without collisions; per pair of slots the kerning between
// their glyphs, or that a ligature joins them, in rows made for the characters
// that precede others. A cell names its kerning among the few values a font
// kerns by.
pub(crate) struct PlainChars {
    slots: Box<[u64; SLOTS]>,
    // For each slot, the number of its row in `rows`, from 1; 0 for a slot
    // with no row yet.
    row_of: Box<[u8; SLOTS]>,
    rows: Vec<[u8; SLOTS]>,
    kerns: Vec<i16>,
    // Whether a character given since `take_inked` has a glyph whose ink
    // leaves its advance or the band of its typeface's ASCII ink.
    inked: bool,
}

// Result of attempting to shape and pack a short ASCII run using only already
// cached `PlainChars` entries without constructing `PlainLookup`.
#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
pub(crate) enum CachedShortAscii {
    Packed(ShortPackedAscii),
    Joins,
    Miss,
}

// A plain character as its slot holds it: its glyph, its advance and whether
// its glyph may kern with or join the glyph after it.
#[derive(Clone, Copy)]
pub(crate) struct PlainChar(NonZeroU64);

impl PlainChar {
    #[inline]
    pub(crate) fn glyph(self) -> u16 {
        low_bits(self.0.get() >> 16)
    }

    #[inline]
    pub(crate) fn advance(self) -> i16 {
        low_bits(self.0.get()).cast_signed()
    }

    #[inline]
    pub(crate) fn pairs(self) -> bool {
        self.0.get() & PAIRS != 0
    }

    #[inline]
    fn slot(self) -> usize {
        slot_of(self.0.get() >> 32)
    }
}

#[inline]
fn low_bits(bits: u64) -> u16 {
    u16::try_from(bits & 0xFFFF).unwrap_or(0)
}

// The slot of the character `code`, with other bits above it or none.
#[inline]
fn slot_of(code: u64) -> usize {
    usize::from(low_bits(code & SLOT_MASK))
}

// What a font reads for a plain character: its glyph, its advance,
// whether its glyph may kern with or join the glyph after it, and whether
// its ink leaves its advance or the band of its typeface's ASCII ink.
pub(crate) struct CharGlyph {
    pub(crate) glyph: u32,
    pub(crate) advance: i32,
    pub(crate) pairs: bool,
    pub(crate) inks_out: bool,
}

// What stands between the glyphs of two characters side by side.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PairFit {
    // The kerning the first takes, in font units.
    Kern(i32),
    // A ligature joins them: the pair is not plain.
    Joins,
}

const SLOT_BITS: u32 = 7;
const SLOTS: usize = 1 << SLOT_BITS;
const SLOT_MASK: u64 = (1 << SLOT_BITS) - 1;
// A slot holds its character in bits 32 to 52, the character's glyph in
// bits 16 to 31 and its advance in the low 16. `FILLED` marks a slot that
// holds a character, `PLAIN` one whose character is plain, `PAIRS` one
// whose glyph may kern with or join the next and `INKS_OUT` one whose
// glyph's ink leaves its advance or the band of its typeface's ASCII ink.
const FILLED: u64 = 1 << 63;
const PLAIN: u64 = 1 << 62;
const PAIRS: u64 = 1 << 61;
const INKS_OUT: u64 = 1 << 60;
// A pair cell not read yet, one a ligature joins and one with no kerning;
// a cell from `KERNED` on holds the kerning `kerns` holds at its distance
// from `KERNED`.
const UNREAD: u8 = 0;
const JOINS: u8 = 1;
const UNKERNED: u8 = 2;
const KERNED: u8 = 3;
const MOST_KERNS: usize = (u8::MAX - KERNED) as usize + 1;

impl Default for PlainChars {
    fn default() -> Self {
        Self {
            slots: Box::new([0; SLOTS]),
            row_of: Box::new([0; SLOTS]),
            rows: Vec::new(),
            kerns: Vec::new(),
            inked: false,
        }
    }
}

impl PlainChars {
    // The bytes the slots, the rows and the kerning take.
    pub(crate) fn bytes(&self) -> usize {
        size_of_val(&*self.slots)
            + size_of_val(&*self.row_of)
            + self.rows.capacity() * size_of::<[u8; SLOTS]>()
            + self.kerns.capacity() * size_of::<i16>()
    }

    // The glyph of `ch` and its advance when `ch` is plain, from its slot,
    // or from `read` of `ch` the first time. A glyph or an advance a slot
    // cannot hold is not plain.
    #[inline]
    pub(crate) fn char(
        &mut self,
        ch: char,
        read: &impl Fn(char) -> Option<CharGlyph>,
    ) -> Option<PlainChar> {
        let code = u64::from(u32::from(ch));
        let packed = self.slots[slot_of(code)];
        if (packed & !(PAIRS | 0xFFFF_FFFF)) == (FILLED | PLAIN | (code << 32)) {
            return NonZeroU64::new(packed).map(PlainChar);
        }
        let known = (FILLED >> 32) | code;
        self.uncommon_char((packed, known), ch, read)
    }

    // Shapes and packs a short (1..=6 byte) printable ASCII run purely from
    // cached `slots` and `rows` with no `&mut` aliasing or `PlainLookup` setup.
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn shape_short_ascii_cached(&self, bytes: &[u8], scale: f32) -> CachedShortAscii {
        const TAG_MASK: u64 = !((PAIRS | INKS_OUT) >> 32);
        const TAG_BASE: u64 = (FILLED | PLAIN) >> 32;
        let Some((&first, rest)) = bytes.split_first() else {
            return CachedShortAscii::Miss;
        };
        if rest.len() >= INLINE_GLYPHS {
            return CachedShortAscii::Miss;
        }
        let Ok(len) = u8::try_from(rest.len() + 1) else {
            return CachedShortAscii::Miss;
        };
        let slots = &*self.slots;
        let mut prev_slot = usize::from(first & 0x7F);
        let mut prev_packed = slots[prev_slot];
        if ((prev_packed >> 32) & TAG_MASK) != (TAG_BASE | u64::from(first)) {
            return CachedShortAscii::Miss;
        }
        let mut inked_bits = prev_packed & INKS_OUT;
        let mut prev_adv = i32::from(low_bits(prev_packed).cast_signed());
        let mut prev_unsafe = 0u32;
        let mut packer = ShortAsciiPacker::new(scale);
        for (index, &byte) in rest.iter().enumerate() {
            let cur_slot = usize::from(byte & 0x7F);
            let packed = slots[cur_slot];
            if ((packed >> 32) & TAG_MASK) != (TAG_BASE | u64::from(byte)) {
                return CachedShortAscii::Miss;
            }
            inked_bits |= packed & INKS_OUT;
            let mut next_unsafe = 0u32;
            if (prev_packed & PAIRS) != 0 {
                match self.pair_slots(prev_slot, cur_slot) {
                    Some(PairFit::Kern(0)) => {}
                    Some(PairFit::Kern(kern)) => {
                        prev_adv += kern;
                        next_unsafe = 1 << 31;
                    }
                    Some(PairFit::Joins) => return CachedShortAscii::Joins,
                    None => return CachedShortAscii::Miss,
                }
            }
            packer.push(index, low_bits(prev_packed >> 16), prev_adv, prev_unsafe);
            prev_slot = cur_slot;
            prev_packed = packed;
            prev_adv = i32::from(low_bits(packed).cast_signed());
            prev_unsafe = next_unsafe;
        }
        packer.push(
            rest.len(),
            low_bits(prev_packed >> 16),
            prev_adv,
            prev_unsafe,
        );
        match packer.finish(len) {
            Some(mut packed) => {
                packed.inks_out = inked_bits != 0;
                CachedShortAscii::Packed(packed)
            }
            None => CachedShortAscii::Joins,
        }
    }

    // Fast path of [`Self::char`] for a byte known to be ASCII (`byte < 128`).
    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn ascii_byte(
        &mut self,
        byte: u8,
        read: &impl Fn(char) -> Option<CharGlyph>,
    ) -> Option<PlainChar> {
        let code = u64::from(byte);
        let packed = self.slots[usize::from(byte & 0x7F)];
        if (packed & !(PAIRS | 0xFFFF_FFFF)) == (FILLED | PLAIN | (code << 32)) {
            return NonZeroU64::new(packed).map(PlainChar);
        }
        let known = (FILLED >> 32) | code;
        self.uncommon_char((packed, known), char::from(byte), read)
    }

    // Whether a character given since the last call has a glyph whose ink
    // leaves its advance or the band of its typeface's ASCII ink.
    pub(crate) fn take_inked(&mut self) -> bool {
        std::mem::take(&mut self.inked)
    }

    // `char` of a character its slot holds as plain with a glyph whose ink
    // reaches out, holds as not plain, or does not hold, `packed` holding
    // another or none: `read` reads it. Out of line, as text meets each
    // character once and few glyphs ink out.
    #[inline(never)]
    fn uncommon_char(
        &mut self,
        (packed, known): (u64, u64),
        ch: char,
        read: &impl Fn(char) -> Option<CharGlyph>,
    ) -> Option<PlainChar> {
        if (packed >> 32) & !((PAIRS | INKS_OUT) >> 32) == known | (PLAIN >> 32) {
            self.inked = true;
            return NonZeroU64::new(packed).map(PlainChar);
        }
        if packed >> 32 == known {
            return None;
        }
        let plain = read(ch).and_then(|read| {
            let glyph = u16::try_from(read.glyph).ok()?;
            let advance = i16::try_from(read.advance).ok()?;
            let pairs = if read.pairs { PAIRS } else { 0 };
            let inks_out = if read.inks_out { INKS_OUT } else { 0 };
            self.inked |= read.inks_out;
            let measures = u64::from(glyph) << 16 | u64::from(advance.cast_unsigned());
            Some(PLAIN | pairs | inks_out | measures)
        });
        let slot = slot_of(known);
        if packed & FILLED != 0 {
            self.forget(slot);
        }
        let packed = known << 32 | plain.unwrap_or(0);
        self.slots[slot] = packed;
        plain.and_then(|_| NonZeroU64::new(packed)).map(PlainChar)
    }

    // What stands between the glyphs of `first` and `second`, when a text met
    // the pair before.
    #[inline]
    pub(crate) fn pair(&self, first: PlainChar, second: PlainChar) -> Option<PairFit> {
        self.pair_slots(first.slot(), second.slot())
    }

    #[inline]
    fn pair_slots(&self, first_slot: usize, second_slot: usize) -> Option<PairFit> {
        let row = usize::from(self.row_of[first_slot]).checked_sub(1)?;
        match self.rows.get(row)?[second_slot] {
            UNREAD => None,
            JOINS => Some(PairFit::Joins),
            UNKERNED => Some(PairFit::Kern(0)),
            kerned => {
                let kern = *self.kerns.get(usize::from(kerned - KERNED))?;
                Some(PairFit::Kern(i32::from(kern)))
            }
        }
    }

    // `pair` of a pair whose cell is not read yet, or whose first
    // character has no row yet: `read` reads it. Out of line, as text meets
    // each pair once.
    #[inline(never)]
    pub(crate) fn read_pair(
        &mut self,
        first: PlainChar,
        second: PlainChar,
        read: impl FnOnce() -> PairFit,
    ) -> PairFit {
        let number = &mut self.row_of[first.slot()];
        if *number == 0 {
            // A plan meets a few rows' worth of characters; room for more
            // goes unused.
            self.rows.reserve_exact(1);
            self.rows.push([UNREAD; SLOTS]);
            *number = u8::try_from(self.rows.len()).unwrap_or(u8::MAX);
        }
        let row = usize::from(*number - 1);
        let fit = read();
        // A cell holds what stands between the glyphs its slots hold now:
        // `second` took the slot of `first` from it when they share one.
        if first.slot() == second.slot() && first.glyph() != second.glyph() {
            return fit;
        }
        let cell = &mut self.rows[row][second.slot()];
        *cell = match fit {
            PairFit::Joins => JOINS,
            PairFit::Kern(0) => UNKERNED,
            PairFit::Kern(kern) => {
                let Some(name) = kern_name(&mut self.kerns, kern) else {
                    return fit;
                };
                name
            }
        };
        fit
    }

    // Drops what pairs knew of the character leaving `slot`, keeping its
    // row for the next character in it; the kerning values stay for the
    // cells that name them.
    fn forget(&mut self, slot: usize) {
        if let Some(number) = self.row_of[slot].checked_sub(1) {
            self.rows[usize::from(number)] = [UNREAD; SLOTS];
        }
        for row in &mut self.rows {
            row[slot] = UNREAD;
        }
    }
}

// The cell that names `kern` among `kerns`, which it joins when new; `None`
// when `kern` is not an `i16` or the cells name as many values as they can.
fn kern_name(kerns: &mut Vec<i16>, kern: i32) -> Option<u8> {
    let kern = i16::try_from(kern).ok()?;
    let index = match kerns.iter().position(|&known| known == kern) {
        Some(index) => index,
        None if kerns.len() < MOST_KERNS => {
            kerns.push(kern);
            kerns.len() - 1
        }
        None => return None,
    };
    u8::try_from(index).ok().map(|index| index + KERNED)
}
