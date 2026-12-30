use cranpose_ui_graphics::Rect;

use crate::{
    bidi_level::BidiLevel,
    body_lines::{BodyLines, RunSlice},
    glyph_ink::InkReach,
    glyph_scratch::GlyphScratch,
    index_range::{narrow, widen},
    laid_glyphs::{LaidGlyphs, RunGlyphs},
    layout_input::LayoutInput,
    paragraph::TextAlign,
    single_line_run::SingleLineContext,
    small_one::{SmallOne, SmallOneWord},
    synthesized_style::SynthesizedStyle,
    text_layout::{GlyphRun, LayoutLine, LineRun, WidthRange},
    typeface::Typeface,
};

const FLAG_DID_OVERFLOW_HEIGHT: u8 = 1 << 0;
const FLAG_RTL: u8 = 1 << 1;
const FLAG_OFF_INDENT: u8 = 1 << 2;
const FLAG_FOLLOWS_MAX: u8 = 1 << 3;
const FLAG_SYNTHESIZED_ITALIC: u8 = 1 << 4;
const HOLD_SHIFT: u8 = 5;
const HOLD_MASK: u8 = 0b11 << HOLD_SHIFT;
const FLAG_LINES_ALIGN_APART: u8 = 1 << 7;
const HOLD_NONE: u8 = 0;
const HOLD_ALL: u8 = 1;
const HOLD_FROM_WIDEST: u8 = 2;
const HOLD_EXTRA: u8 = 3;
// High byte of `BodyLines::meta`: bits 0..=1 hold `InkReach`; bits 2..=3 cache
// `synthesizes` and `has_glyphs` so `TextLayoutBody::to_layout` reads them in
// two bit tests without walking `BodyLines` or `LaidGlyphs`.
const META_INK_MASK: u8 = 0b11;
const META_SYNTHESIZES: u8 = 1 << 2;
const META_HAS_GLYPHS: u8 = 1 << 3;

// What a layout holds at every width it is aligned at.
#[derive(Clone, Debug)]
pub(crate) struct LayoutBody {
    // Most text uses one typeface, held inline in one word; paragraphs with
    // two or more typefaces store their face slice in `LayoutBodyExtras::faces`.
    first_face: Option<Typeface>,
    // Shared with the bodies copied to place the lines anew.
    pub(crate) glyphs: LaidGlyphs,
    // Holds lines/runs and any cold `LayoutBodyExtras` inline in its boxed variants.
    pub(crate) lines: BodyLines,
    // How far the glyphs reach, as `TextLayout::glyph_reach` gives it.
    pub(crate) glyph_reach: Rect,
    // The widest line with its indent.
    pub(crate) widest: f32,
    pub(crate) height: f32,
    // The first line's height before the paragraph's edges trim it.
    pub(crate) advance: f32,
    // What the width the lines wrap at follows: the max intrinsic width
    // rounded up to whole device pixels.
    pub(crate) content_width: f32,
}

const _: () = assert!(
    size_of::<LayoutBody>() <= 96,
    "LayoutBody stays at most 96 B"
);

impl PartialEq for LayoutBody {
    fn eq(&self, other: &Self) -> bool {
        self.faces() == other.faces()
            && self.glyphs == other.glyphs
            && self.glyph_reach == other.glyph_reach
            && self.widest == other.widest
            && self.height == other.height
            && self.advance == other.advance
            && self.hold() == other.hold()
            && self.content_width == other.content_width
            && self.line_width() == other.line_width()
            && self.shaped_len() == other.shaped_len()
            && self.synthesized() == other.synthesized()
            && self.ink_reach() == other.ink_reach()
            && (self.flags() & !HOLD_MASK) == (other.flags() & !HOLD_MASK)
            && self
                .lines
                .eq_with_context(&other.lines, self.line_context())
    }
}

impl Default for LayoutBody {
    fn default() -> Self {
        Self {
            first_face: None,
            glyphs: LaidGlyphs::default(),
            lines: BodyLines::default(),
            glyph_reach: Rect::default(),
            widest: 0.0,
            height: 0.0,
            advance: 0.0,
            content_width: 0.0,
        }
    }
}

impl LayoutBody {
    #[inline]
    fn flags(&self) -> u8 {
        self.lines.meta().to_le_bytes()[0]
    }

    #[inline]
    fn set_flags(&mut self, flags: u8) {
        let [_, reach] = self.lines.meta().to_le_bytes();
        self.lines.set_meta(u16::from_le_bytes([flags, reach]));
    }

    #[inline]
    pub(crate) fn ink_reach(&self) -> InkReach {
        match self.lines.meta().to_le_bytes()[1] & META_INK_MASK {
            1 => InkReach::Lines,
            2 => InkReach::Glyphs,
            _ => InkReach::Within,
        }
    }

    #[inline]
    pub(crate) fn set_ink_reach(&mut self, reach: InkReach) {
        let [flags, high] = self.lines.meta().to_le_bytes();
        let encoded = match reach {
            InkReach::Within => 0,
            InkReach::Lines => 1,
            InkReach::Glyphs => 2,
        };
        let next = (high & !META_INK_MASK) | encoded;
        self.lines.set_meta(u16::from_le_bytes([flags, next]));
    }

    #[inline]
    pub(crate) fn draw_flags(&self) -> (bool, bool) {
        let high = self.lines.meta().to_le_bytes()[1];
        (
            (high & META_SYNTHESIZES) != 0,
            (high & META_HAS_GLYPHS) != 0,
        )
    }

    #[inline]
    pub(crate) fn set_draw_flags(&mut self, (synthesizes, has_glyphs): (bool, bool)) {
        let [flags, high] = self.lines.meta().to_le_bytes();
        let mut next = high & !(META_SYNTHESIZES | META_HAS_GLYPHS);
        if synthesizes {
            next |= META_SYNTHESIZES;
        }
        if has_glyphs {
            next |= META_HAS_GLYPHS;
        }
        self.lines.set_meta(u16::from_le_bytes([flags, next]));
    }

    #[inline]
    fn flag(&self, bit: u8) -> bool {
        (self.flags() & bit) != 0
    }

    #[inline]
    fn set_flag(&mut self, bit: u8, value: bool) {
        let flags = if value {
            self.flags() | bit
        } else {
            self.flags() & !bit
        };
        self.set_flags(flags);
    }

    #[inline]
    pub(crate) fn line_context(&self) -> SingleLineContext {
        SingleLineContext {
            height: self.height,
            widest: self.widest,
            glyph_len: self.glyphs.len(),
        }
    }

    #[inline]
    pub(crate) fn did_overflow_height(&self) -> bool {
        self.flag(FLAG_DID_OVERFLOW_HEIGHT)
    }

    #[inline]
    pub(crate) fn set_did_overflow_height(&mut self, value: bool) {
        self.set_flag(FLAG_DID_OVERFLOW_HEIGHT, value);
    }

    #[inline]
    pub(crate) fn or_rtl(&mut self, rtl: bool) {
        if rtl {
            self.set_flag(FLAG_RTL, true);
        }
    }

    #[inline]
    pub(crate) fn follows_max(&self) -> bool {
        self.flag(FLAG_FOLLOWS_MAX)
    }

    #[inline]
    pub(crate) fn set_follows_max(&mut self, value: bool) {
        self.set_flag(FLAG_FOLLOWS_MAX, value);
    }

    #[inline]
    pub(crate) fn hold(&self) -> Option<WidthRange> {
        match (self.flags() & HOLD_MASK) >> HOLD_SHIFT {
            HOLD_NONE => None,
            HOLD_ALL => Some(WidthRange::ALL),
            HOLD_FROM_WIDEST => Some(WidthRange {
                min: self.widest,
                max: f32::INFINITY,
            }),
            _ => self.lines.extras().and_then(|extras| extras.hold),
        }
    }

    pub(crate) fn set_hold(&mut self, hold: Option<WidthRange>) {
        let base_flags = self.flags() & !HOLD_MASK;
        self.set_flags(base_flags);
        match hold {
            None => {
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.hold = None;
                }
            }
            Some(range)
                if range.min.to_bits() == f32::NEG_INFINITY.to_bits()
                    && range.max.to_bits() == f32::INFINITY.to_bits() =>
            {
                self.set_flags(base_flags | (HOLD_ALL << HOLD_SHIFT));
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.hold = None;
                }
            }
            Some(range)
                if range.min.to_bits() == self.widest.to_bits()
                    && range.max.to_bits() == f32::INFINITY.to_bits() =>
            {
                self.set_flags(base_flags | (HOLD_FROM_WIDEST << HOLD_SHIFT));
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.hold = None;
                }
            }
            Some(range) => {
                self.set_flags(base_flags | (HOLD_EXTRA << HOLD_SHIFT));
                self.lines.extras_mut().hold = Some(range);
            }
        }
    }

    #[inline]
    pub(crate) fn id(&self) -> u32 {
        self.lines.id()
    }

    #[inline]
    pub(crate) fn set_id(&mut self, id: u32) {
        self.lines.set_id(id);
    }

    #[inline]
    pub(crate) fn advance(&self) -> f32 {
        self.advance
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn max_widths_kept_at(&self, min_width: f32, wrap: f32, width: f32) -> (f32, f32) {
        if !self.follows_max() {
            (f32::NEG_INFINITY, f32::INFINITY)
        } else if width >= self.content_width.max(min_width) {
            (width, f32::INFINITY)
        } else if let Some(hold) = self
            .hold()
            .filter(|_| self.line_width().max(min_width) <= wrap)
        {
            let low = hold.min.max(width);
            let high = hold.max.min(self.content_width).next_down();
            if low <= high {
                (low, high)
            } else {
                (wrap, wrap)
            }
        } else {
            (wrap, wrap)
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn holds_wrap(&self, current_wrap: f32, target_wrap: f32) -> bool {
        match self.hold() {
            Some(hold) => hold.min <= target_wrap && target_wrap < hold.max,
            None => target_wrap.to_bits() == current_wrap.to_bits(),
        }
    }

    #[inline]
    pub(crate) fn line_width(&self) -> f32 {
        self.lines
            .extras()
            .and_then(|extras| extras.line_width)
            .unwrap_or(self.content_width)
    }

    #[inline]
    pub(crate) fn set_line_width(&mut self, line_width: f32) {
        if line_width.to_bits() == self.content_width.to_bits() {
            if let Some(extras) = self.lines.extras_mut_if_present() {
                extras.line_width = None;
            }
        } else {
            self.lines.extras_mut().line_width = Some(line_width);
        }
    }

    #[inline]
    pub(crate) fn shaped_len(&self) -> usize {
        self.lines
            .extras()
            .and_then(|extras| extras.shaped)
            .map_or_else(|| self.glyphs.len(), widen)
    }

    #[inline]
    pub(crate) fn set_shaped(&mut self, shaped: usize) {
        if shaped == self.glyphs.len() {
            if let Some(extras) = self.lines.extras_mut_if_present() {
                extras.shaped = None;
            }
        } else {
            self.lines.extras_mut().shaped = Some(narrow(shaped));
        }
    }

    #[inline]
    pub(crate) fn lines_reach(&self) -> (f32, f32) {
        if let Some(single) = self.lines.single() {
            return (single.left, single.left + self.widest);
        }
        (0..self.lines.len())
            .map(|index| {
                let line = self.line(index);
                (line.left, line.right())
            })
            .reduce(|(left, right), (line_left, line_right)| {
                (left.min(line_left), right.max(line_right))
            })
            .unwrap_or_default()
    }

    #[inline]
    pub(crate) fn synthesized(&self) -> SynthesizedStyle {
        SynthesizedStyle {
            bold_size: self
                .lines
                .extras()
                .and_then(|extras| extras.synthesized_bold),
            italic: self.flag(FLAG_SYNTHESIZED_ITALIC),
        }
    }

    #[inline]
    pub(crate) fn set_synthesized(&mut self, style: SynthesizedStyle) {
        match style.bold_size {
            Some(size) => self.lines.extras_mut().synthesized_bold = Some(size),
            None => {
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.synthesized_bold = None;
                }
            }
        }
        self.set_flag(FLAG_SYNTHESIZED_ITALIC, style.italic);
    }

    #[inline]
    pub(crate) fn line(&self, index: usize) -> LayoutLine {
        self.lines.line(index, self.height, self.widest)
    }

    #[inline]
    pub(crate) fn line_runs(&self, index: usize) -> RunSlice<'_> {
        self.lines.line_runs(index, self.line_context())
    }

    // The glyph runs of `line`, left to right.
    pub(crate) fn glyph_runs(&self, line: usize) -> impl Iterator<Item = GlyphRun<'_>> + '_ {
        let layout_line = self.line(line);
        let runs = self.line_runs(line);
        let count = runs.len();
        (0..count).map(move |index| {
            let run = runs[index];
            GlyphRun {
                typeface: &self.faces()[widen(run.face)],
                size: run.size,
                glyphs: self.glyphs.run(run.glyphs.range()),
                offsets: self.glyphs.offsets(run.glyphs.range()),
                run,
                pen: layout_line.left + run.left(),
                baseline: layout_line.baseline,
            }
        })
    }

    // Direct plain run for a single compact line and face without offsets:
    // skips `LayoutLine`, `RunSlice`, `LineRun`, and the `glyph_runs` closure.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn single_plain_run(&self) -> Option<crate::text_layout::PlainGlyphRun<'_>> {
        if let BodyLines::Single { single, .. } = &self.lines
            && let Some(typeface) = self.first_face.as_ref()
            && let LaidGlyphs::Plain(glyphs) = &self.glyphs
        {
            let scale = single.size / f32::from(typeface.units_per_em());
            let plain = glyphs.all().plain_glyphs(single.left, scale)?;
            return Some(crate::text_layout::PlainGlyphRun {
                typeface,
                size: single.size,
                baseline: single.baseline,
                glyphs: plain,
            });
        }
        None
    }

    // The width the lines wrap at between `min_width` and `max_width`, as
    // Compose's `finalMaxWidth` gives it.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn wrap_width(&self, min_width: f32, max_width: f32) -> f32 {
        let max_width = if self.follows_max() {
            max_width
        } else {
            f32::INFINITY
        };
        // Equal ends fix the width; a min past the max leaves the max.
        if min_width >= max_width {
            max_width
        } else {
            self.content_width.max(min_width).min(max_width)
        }
    }

    // The width of the paragraph between `min_width` and `max_width`: the
    // width its lines wrap at, save that lines that wrap take the widest of
    // them when Compose's `width` does.
    #[inline]
    pub(crate) fn width_between(&self, min_width: f32, max_width: f32) -> f32 {
        self.width_at(self.wrap_width(min_width, max_width), min_width)
    }

    // `width_between` for `wrap`, the width its lines wrap at.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn width_at(&self, wrap: f32, min_width: f32) -> f32 {
        if self.lines.is_single() {
            wrap
        } else {
            self.width_at_non_single(wrap, min_width)
        }
    }

    fn width_at_non_single(&self, wrap: f32, min_width: f32) -> f32 {
        if self.lines.len() == 1 {
            wrap
        } else {
            self.line_width().max(min_width).min(wrap)
        }
    }

    // The shaped glyphs, when no ellipsis or hyphen added others after them:
    // a relayout that adds none either keeps them as they are.
    pub(crate) fn shaped_glyphs(&self) -> Option<&LaidGlyphs> {
        (self.glyphs.len() == self.shaped_len()).then_some(&self.glyphs)
    }

    // Copies the shaped glyphs for `range` starting at `from` into `out` and
    // returns the index after the last one copied.
    pub(crate) fn take_shaped_glyphs(
        &self,
        from: usize,
        range: &std::ops::Range<usize>,
        out: &mut GlyphScratch,
    ) -> usize {
        self.glyphs.take(from..self.shaped_len(), range, out)
    }

    // The glyphs of `run` and their typeface.
    pub(crate) fn run_glyphs(&self, run: &LineRun) -> (RunGlyphs<'_>, &Typeface) {
        (
            self.glyphs.run(run.glyphs.range()),
            &self.faces()[widen(run.face)],
        )
    }

    // Compact visual fingerprint of `line` (horizontal placement, width,
    // stretch, and text byte length), ignoring vertical baseline so shifted
    // suffixes still match across consecutive frames.
    pub(crate) fn line_fingerprint(&self, line: usize) -> u64 {
        if line >= self.lines.len() {
            return 0;
        }
        let l = self.line(line);
        let a = u64::from(l.left.to_bits()) | (u64::from(l.width.to_bits()) << 32);
        let b = u64::from(l.stretch.to_bits()) | ((l.text.range().len() as u64) << 32);
        a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.rotate_left(17)
    }

    // Whether `line` in `self` and `other_line` in `other` place identical
    // glyphs, advances, offsets, typefaces, sizes, horizontal geometry, and
    // spacing, apart from vertical baseline position.
    pub(crate) fn line_matches_glyphs(&self, line: usize, other: &Self, other_line: usize) -> bool {
        if line >= self.lines.len()
            || other_line >= other.lines.len()
            || self.glyphs.has_offsets()
            || other.glyphs.has_offsets()
            || self.faces() != other.faces()
        {
            return false;
        }
        let a = self.line(line);
        let b = other.line(other_line);
        if a.left.to_bits() != b.left.to_bits()
            || a.width.to_bits() != b.width.to_bits()
            || a.stretch.to_bits() != b.stretch.to_bits()
            || a.level != b.level
            || a.flags.is_ellipsized() != b.flags.is_ellipsized()
        {
            return false;
        }
        let a_runs = self.line_runs(line);
        let b_runs = other.line_runs(other_line);
        if a_runs.len() != b_runs.len() {
            return false;
        }
        for i in 0..a_runs.len() {
            let (ra, rb) = (&a_runs[i], &b_runs[i]);
            let ga = ra.glyphs.range();
            let gb = rb.glyphs.range();
            if !run_matches_geometry(ra, rb)
                || ga.len() != gb.len()
                || !self.glyphs.run(ga).matches_visual(
                    other.glyphs.run(gb),
                    ra.text.start() as i64 - rb.text.start() as i64,
                )
            {
                return false;
            }
        }
        true
    }

    #[inline]
    pub(crate) fn first_face(&self) -> Option<&Typeface> {
        self.first_face.as_ref().or_else(|| self.faces().first())
    }

    #[inline]
    pub(crate) fn faces(&self) -> &[Typeface] {
        if let Some(face) = self.first_face.as_ref() {
            std::slice::from_ref(face)
        } else {
            self.lines
                .extras()
                .map_or(&[], |extras| extras.faces.as_slice())
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(crate) fn from_short_ascii(prepared: crate::text_layouter::PreparedShortAscii) -> Self {
        let hold = prepared.hold;
        let (hold_bits, hold_extra) = if hold.min.to_bits() == f32::NEG_INFINITY.to_bits()
            && hold.max.to_bits() == f32::INFINITY.to_bits()
        {
            (HOLD_ALL << HOLD_SHIFT, false)
        } else if hold.min.to_bits() == prepared.widest.to_bits()
            && hold.max.to_bits() == f32::INFINITY.to_bits()
        {
            (HOLD_FROM_WIDEST << HOLD_SHIFT, false)
        } else {
            (HOLD_EXTRA << HOLD_SHIFT, true)
        };
        let flags = hold_bits
            | if prepared.follows_max {
                FLAG_FOLLOWS_MAX
            } else {
                0
            }
            | if prepared.synthesized.italic {
                FLAG_SYNTHESIZED_ITALIC
            } else {
                0
            };
        let ink_bits = match prepared.ink_reach {
            InkReach::Within => 0,
            InkReach::Lines => 1,
            InkReach::Glyphs => 2,
        };
        let high = ink_bits
            | META_HAS_GLYPHS
            | if prepared.synthesizes {
                META_SYNTHESIZES
            } else {
                0
            };
        let meta = u16::from_le_bytes([flags, high]);
        let mut body = Self {
            first_face: Some(prepared.typeface),
            glyphs: prepared.glyphs,
            lines: BodyLines::from_single(prepared.single, meta, crate::text_layout::next_id()),
            glyph_reach: Rect::default(),
            widest: prepared.widest,
            height: prepared.height,
            advance: prepared.advance,
            content_width: prepared.content_width,
        };
        if hold_extra {
            body.lines.extras_mut().hold = Some(hold);
        }
        if let Some(bold_size) = prepared.synthesized.bold_size {
            body.lines.extras_mut().synthesized_bold = Some(bold_size);
        }
        let aligned = !matches!(
            prepared.align,
            TextAlign::Start | TextAlign::Left | TextAlign::Unspecified
        );
        if aligned {
            body.align_lines(prepared.wrap, prepared.align);
        }
        body.finish_short_ascii_reach(
            prepared.ink_reach,
            prepared.widest,
            prepared.band_past_y_h,
            aligned,
        );
        body
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    fn finish_short_ascii_reach(
        &mut self,
        ink_reach: InkReach,
        widest: f32,
        band_past_y_h: Option<(f32, f32)>,
        aligned: bool,
    ) {
        let lines_rect = |body: &Self| {
            let (left, width) = if aligned {
                let (left, right) = body.lines_reach();
                (left, right - left)
            } else {
                (0.0, widest)
            };
            Rect {
                x: left,
                y: 0.0,
                width,
                height: 0.0,
            }
        };
        match ink_reach {
            InkReach::Within => {
                self.glyph_reach = lines_rect(self);
            }
            InkReach::Lines => {
                let lines = lines_rect(self);
                self.glyph_reach = match band_past_y_h {
                    Some((y, band_height)) => lines.union(Rect {
                        x: lines.x,
                        y,
                        width: lines.width,
                        height: band_height,
                    }),
                    None => lines,
                };
            }
            InkReach::Glyphs => crate::text_layout::update_glyph_reach(self, InkReach::Glyphs),
        }
    }

    pub(crate) fn set_faces(&mut self, faces: SmallOneWord<Typeface>) {
        match faces {
            SmallOne::Empty => {
                self.first_face = None;
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.faces.clear();
                }
            }
            SmallOne::One(face) => {
                self.first_face = Some(face);
                if let Some(extras) = self.lines.extras_mut_if_present() {
                    extras.faces.clear();
                }
            }
            SmallOne::Many(mut list) => match list.len() {
                0 => {
                    self.first_face = None;
                    if let Some(extras) = self.lines.extras_mut_if_present() {
                        extras.faces.clear();
                    }
                }
                1 => {
                    self.first_face = list.pop();
                    if let Some(extras) = self.lines.extras_mut_if_present() {
                        extras.faces.clear();
                    }
                }
                _ => {
                    self.first_face = None;
                    self.lines.extras_mut().faces = *list;
                }
            },
        }
    }

    pub(crate) fn face_index(&mut self, face: &Typeface) -> usize {
        if let Some(index) = self.faces().iter().position(|known| known == face) {
            return index;
        }
        if self.first_face.is_none()
            && self
                .lines
                .extras()
                .is_none_or(|extras| extras.faces.is_empty())
        {
            self.first_face = Some(face.clone());
            return 0;
        }
        if let Some(first) = self.first_face.take() {
            self.lines.extras_mut().faces = vec![first, face.clone()];
            return 1;
        }
        let list = &mut self.lines.extras_mut().faces;
        list.push(face.clone());
        list.len() - 1
    }

    // Empties the body while returning any spilled face list for reuse.
    pub(crate) fn clear_for_reuse(&mut self) -> SmallOneWord<Typeface> {
        let mut faces = self
            .lines
            .extras_mut_if_present()
            .map_or_else(Vec::new, |extras| std::mem::take(&mut extras.faces));
        self.clear();
        faces.clear();
        if faces.capacity() > 0 {
            SmallOne::Many(Box::new(faces))
        } else {
            SmallOne::Empty
        }
    }

    // Takes newly shaped glyphs from `glyphs` into `self` (using `spare_glyphs`
    // storage), keeping existing glyphs on a relayout that added none.
    pub(crate) fn take_glyphs(&mut self, glyphs: &mut GlyphScratch, spare_glyphs: &mut LaidGlyphs) {
        if self.glyphs.len() != glyphs.len() {
            self.glyphs = LaidGlyphs::new_in(glyphs, std::mem::take(spare_glyphs));
        }
        glyphs.end_text();
    }

    // Records `pending_hold` adjusted for rounding slack and aligns lines that
    // do not stay at their indents.
    pub(crate) fn finish_hold_and_align(
        &mut self,
        input: &LayoutInput<'_>,
        pending_hold: Option<WidthRange>,
    ) {
        let slack = input.lengths.fit_slack();
        self.set_hold(pending_hold.map(|hold| slack.map_or(hold, |slack| hold.less(slack))));
        // New lines start at their indents, unstretched.
        let align = input.paragraph.text_align;
        if !self.keeps_lines_at_indent(align) {
            let width = self.width_between(input.min_width, input.max_width);
            self.align_lines(width, align);
        }
    }

    // Empties the body, keeping the storage of all but its shared glyphs.
    pub(crate) fn clear(&mut self) {
        self.first_face = None;
        self.glyphs = LaidGlyphs::default();
        self.lines.clear();
        self.glyph_reach = Rect::default();
        self.widest = 0.0;
        self.height = 0.0;
        self.advance = 0.0;
        self.content_width = 0.0;
        self.set_id(0);
        self.lines.set_meta(0);
    }

    // Gives back the room of the faces, lines and runs past four times their
    // length, as a long text left to a short one in the layout they take
    // turns in: a text with half the lines of the last keeps the room their
    // growth left. A body whose parts all sit inline holds no room to give
    // back, so a one-line text pays one test.
    pub(crate) fn give_back_room(&mut self) {
        if self.lines.spilled() {
            self.give_back_spilled_room();
        }
    }

    // Out of line: only a text of several lines, runs or faces needs it.
    #[inline(never)]
    fn give_back_spilled_room(&mut self) {
        self.lines.give_back_room();
    }

    // Whether `align` places every line at its indent and the lines are
    // already positioned at their indent, so aligning at any width is a no-op.
    #[inline]
    pub(crate) fn keeps_aligned_at_indent(&self, align: TextAlign) -> bool {
        self.flags() & (FLAG_RTL | FLAG_LINES_ALIGN_APART | FLAG_OFF_INDENT) == 0
            && matches!(
                align,
                TextAlign::Start | TextAlign::Left | TextAlign::Unspecified
            )
    }

    // Whether `align` places every line at its indent whatever the width:
    // the start and the left do, of lines that run left to right.
    pub(crate) fn keeps_lines_at_indent(&self, align: TextAlign) -> bool {
        self.flags() & (FLAG_RTL | FLAG_LINES_ALIGN_APART) == 0
            && matches!(
                align,
                TextAlign::Start | TextAlign::Left | TextAlign::Unspecified
            )
    }

    // Whether placing the lines across `width` as `align` says moves one:
    // every justified text does, and other text when a line's place across
    // the free width changes.
    pub(crate) fn lines_move(&self, width: f32, align: TextAlign) -> bool {
        if self.keeps_lines_at_indent(align) {
            return self.flag(FLAG_OFF_INDENT);
        }
        if align == TextAlign::Justify {
            return true;
        }
        if let Some(single) = self.lines.single() {
            let line = single.line(self.height, self.widest);
            return line_left(&line, width, align).to_bits() != single.left.to_bits();
        }
        // Placing lines that align in ways of their own tells.
        self.flag(FLAG_LINES_ALIGN_APART)
            || self.lines.any_many_line(|line| {
                line.stretch != 0.0
                    || line_left(line, width, align).to_bits() != line.left.to_bits()
            })
    }

    // Places the lines across `width` as `own` says for each, and as `align`
    // says where that is `Unspecified`. A line on its own keeps what its own
    // paragraph says too.
    pub(crate) fn align_lines_apart(&mut self, own: &[TextAlign], width: f32, align: TextAlign) {
        self.lines.promote_many(self.line_context());
        self.lines.set_aligns(own);
        self.set_flag(FLAG_LINES_ALIGN_APART, true);
        self.align_lines(width, align);
    }

    // Places each line across `width` as `align` says, stretching justified
    // lines to the width. True when a line moved or stretched, moving its
    // glyphs.
    pub(crate) fn align_lines(&mut self, width: f32, align: TextAlign) -> bool {
        self.set_flag(FLAG_OFF_INDENT, false);
        let (height, widest) = (self.height, self.widest);
        if let Some(single) = self.lines.single_mut() {
            let line = single.line(height, widest);
            let free = width - line.width;
            let justified = align == TextAlign::Justify && free != 0.0 && line.flags.stretches();
            if !justified {
                let next_left = line_left(&line, width, align);
                let moved = next_left.to_bits() != single.left.to_bits();
                single.left = next_left;
                if next_left.to_bits() != 0 {
                    self.set_flag(FLAG_OFF_INDENT, true);
                }
                return moved;
            }
            let ctx = self.line_context();
            self.lines.promote_many(ctx);
        }
        let mut moved = false;
        let mut off_indent = false;
        let count = self.lines.len();
        let first_face = self.first_face.as_ref().map(std::slice::from_ref);
        for index in 0..count {
            let Some((line, runs, extra_faces)) = self.lines.line_and_runs_mut(index) else {
                break;
            };
            let faces = first_face.unwrap_or(extra_faces);
            let align = line.flags.align_in(align);
            let (before_left, before_stretch) = (line.left, line.stretch);
            line.stretch = 0.0;
            for run in runs.iter_mut() {
                run.word_spacing = 0.0;
                run.shift = 0.0;
            }
            let free = width - line.indent - line.width;
            // Justified text stretches or shrinks the spaces of each line but
            // the last of its paragraph, as Android's inter-word justification
            // does.
            let justified = align == TextAlign::Justify && free != 0.0 && line.flags.stretches();
            let stretched = justified && justify_line(line, runs, free, faces, &self.glyphs);
            line.left = if stretched {
                0.0
            } else {
                line_left(line, width, align)
            };
            moved |= line.left.to_bits() != before_left.to_bits()
                || line.stretch.to_bits() != before_stretch.to_bits();
            if line.stretch != 0.0 || line.left.to_bits() != line.indent.to_bits() {
                off_indent = true;
            }
        }
        if off_indent {
            self.set_flag(FLAG_OFF_INDENT, true);
        }
        moved
    }
}

// Spreads `free` width over the spaces of the visible text of `line`;
// false when the line has none.
fn justify_line(
    line: &mut LayoutLine,
    runs: &mut [LineRun],
    free: f32,
    faces: &[Typeface],
    glyphs: &LaidGlyphs,
) -> bool {
    let visible_end = widen(line.visible_end);
    let spaces = |run: &LineRun| {
        if run.text.start() >= visible_end {
            return 0;
        }
        let count = glyphs
            .run(run.glyphs.range())
            .iter()
            .filter(|glyph| Some(glyph.id()) == faces[widen(run.face)].space())
            .count();
        u16::try_from(count).unwrap_or(u16::MAX)
    };
    let total: u32 = runs.iter().map(|run| u32::from(spaces(run))).sum();
    if total == 0 {
        return false;
    }
    let per_space = free / f32::from(u16::try_from(total).unwrap_or(u16::MAX));
    let mut shift = 0.0;
    for run in runs {
        run.shift = shift;
        run.spaces = spaces(run);
        if run.spaces > 0 {
            run.word_spacing = per_space;
            shift += per_space * f32::from(run.spaces);
        }
    }
    line.stretch = free;
    true
}

// Where `align` places the left edge of `line` across `width`, unjustified.
fn line_left(line: &LayoutLine, width: f32, align: TextAlign) -> f32 {
    let free = width - line.indent - line.width;
    let left = align_fraction(align, line.level) * free;
    if line.level.is_rtl() {
        left
    } else {
        left + line.indent
    }
}

// How far across the free width of a line `align` places it, in a
// paragraph at `level`.
fn align_fraction(align: TextAlign, level: BidiLevel) -> f32 {
    let start = if level.is_rtl() { 1.0 } else { 0.0 };
    match align {
        TextAlign::Left => 0.0,
        TextAlign::Right => 1.0,
        TextAlign::Center => 0.5,
        TextAlign::Start | TextAlign::Justify | TextAlign::Unspecified => start,
        TextAlign::End => 1.0 - start,
    }
}

fn run_matches_geometry(ra: &LineRun, rb: &LineRun) -> bool {
    ra.face == rb.face
        && ra.size.to_bits() == rb.size.to_bits()
        && ra.spacing.to_bits() == rb.spacing.to_bits()
        && ra.word_spacing.to_bits() == rb.word_spacing.to_bits()
        && ra.spaces == rb.spaces
        && ra.baseline_shift.to_bits() == rb.baseline_shift.to_bits()
        && ra.level == rb.level
        && ra.x.to_bits() == rb.x.to_bits()
        && ra.width.to_bits() == rb.width.to_bits()
        && ra.shift.to_bits() == rb.shift.to_bits()
}
