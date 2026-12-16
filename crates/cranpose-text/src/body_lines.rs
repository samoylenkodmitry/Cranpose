use std::ops::Deref;

use smallvec::SmallVec;

use crate::{
    bidi_level::BidiLevel,
    index_range::{IndexRange, narrow},
    text_layout::{LayoutLine, LineRun},
};

const SINGLE_ELLIPSIZED: u8 = 1 << 0;
const SINGLE_ENDS_PARAGRAPH: u8 = 1 << 1;

// Compact inline form for the common single-line, single-run paragraph without
// extra letter/word spacing, baseline shift, horizontal run offset, indent or
// justification stretch: 40 B total in `BodyLines` vs 112 B for two `SmallOne`s.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SingleLineRun {
    text_end: u32,
    visible_end: u32,
    glyph_end: u32,
    size: f32,
    top: f32,
    baseline: f32,
    pub(crate) left: f32,
    width: f32,
    face: u16,
    level: BidiLevel,
    flags: u8,
}

impl SingleLineRun {
    fn try_from_single(line: LayoutLine, run: LineRun, body_height: f32) -> Option<Self> {
        let face = u16::try_from(run.face).ok()?;
        if line.text.start() != 0
            || line.text != run.text
            || run.glyphs.start() != 0
            || line.runs != IndexRange::from(0..1)
            || line.bottom.to_bits() != body_height.to_bits()
            || line.indent.to_bits() != 0
            || line.stretch.to_bits() != 0
            || line.width.to_bits() != run.width.to_bits()
            || line.level != run.level
            || run.spacing.to_bits() != 0
            || run.word_spacing.to_bits() != 0
            || run.baseline_shift.to_bits() != 0
            || run.x.to_bits() != 0
            || run.shift.to_bits() != 0
            || run.spaces != 0
        {
            return None;
        }
        let mut flags = 0u8;
        if line.ellipsized {
            flags |= SINGLE_ELLIPSIZED;
        }
        if line.ends_paragraph {
            flags |= SINGLE_ENDS_PARAGRAPH;
        }
        Some(Self {
            text_end: narrow(line.text.end()),
            visible_end: line.visible_end,
            glyph_end: narrow(run.glyphs.end()),
            size: run.size,
            top: line.top,
            baseline: line.baseline,
            left: line.left,
            width: line.width,
            face,
            level: line.level,
            flags,
        })
    }

    #[inline]
    pub(crate) fn line(self, body_height: f32) -> LayoutLine {
        LayoutLine {
            text: IndexRange::from(0..self.text_end as usize),
            visible_end: self.visible_end,
            runs: IndexRange::from(0..1),
            top: self.top,
            baseline: self.baseline,
            bottom: body_height,
            left: self.left,
            indent: 0.0,
            width: self.width,
            stretch: 0.0,
            level: self.level,
            ellipsized: (self.flags & SINGLE_ELLIPSIZED) != 0,
            ends_paragraph: (self.flags & SINGLE_ENDS_PARAGRAPH) != 0,
        }
    }

    #[inline]
    pub(crate) fn run(self) -> LineRun {
        LineRun {
            text: IndexRange::from(0..self.text_end as usize),
            glyphs: IndexRange::from(0..self.glyph_end as usize),
            face: u32::from(self.face),
            size: self.size,
            spacing: 0.0,
            spaces: 0,
            word_spacing: 0.0,
            baseline_shift: 0.0,
            level: self.level,
            x: 0.0,
            width: self.width,
            shift: 0.0,
        }
    }
}

const SMALL_MANY_MAX_LEN: usize = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SmallManyLines {
    pub(crate) lines: SmallVec<[LayoutLine; SMALL_MANY_MAX_LEN]>,
    pub(crate) runs: SmallVec<[LineRun; SMALL_MANY_MAX_LEN]>,
}

// A line's runs borrowed as a slice: inline value for `Single`, borrowed slice
// for `Small` and `Large`, avoiding heap allocation while giving every caller `&[LineRun]`.
pub(crate) enum RunSlice<'a> {
    One(LineRun),
    Slice(&'a [LineRun]),
}

impl Deref for RunSlice<'_> {
    type Target = [LineRun];

    #[inline]
    fn deref(&self) -> &[LineRun] {
        match self {
            Self::One(run) => std::slice::from_ref(run),
            Self::Slice(slice) => slice,
        }
    }
}

// Inline single-line, single-run storage (`Single`), a single-box reusable
// buffer (`Small`) for short wrapped texts (2..=8 lines, keeping capacity across
// `clear()`), and exact boxed slices (`Large`) for fresh long paragraphs without
// an extra outer box. Fits in 40 B (vs 112 B for two `SmallOne`s).
#[derive(Clone, Debug, Default)]
pub(crate) enum BodyLines {
    #[default]
    Empty,
    Single(SingleLineRun),
    Small(Box<SmallManyLines>),
    Large {
        lines: Box<[LayoutLine]>,
        runs: Box<[LineRun]>,
    },
}

const _: () = assert!(size_of::<BodyLines>() <= 40, "BodyLines stays at most 40 B");

impl BodyLines {
    #[inline]
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::Single(_) => 1,
            Self::Small(small) => small.lines.len(),
            Self::Large { lines, .. } => lines.len(),
        }
    }

    #[inline]
    pub(crate) fn line(&self, index: usize, body_height: f32) -> LayoutLine {
        match self {
            Self::Single(single) => {
                debug_assert_eq!(index, 0, "single-line layout has only index 0");
                single.line(body_height)
            }
            Self::Small(small) => small.lines[index],
            Self::Large { lines, .. } => lines[index],
            Self::Empty => panic!("line index {index} out of bounds for empty layout"),
        }
    }

    #[inline]
    pub(crate) fn line_runs(&self, index: usize) -> RunSlice<'_> {
        match self {
            Self::Single(single) => {
                debug_assert_eq!(index, 0, "single-line layout has only index 0");
                RunSlice::One(single.run())
            }
            Self::Small(small) => {
                let range = small.lines[index].runs.range();
                RunSlice::Slice(&small.runs[range])
            }
            Self::Large { lines, runs } => {
                let range = lines[index].runs.range();
                RunSlice::Slice(&runs[range])
            }
            Self::Empty => panic!("line index {index} out of bounds for empty layout"),
        }
    }

    #[inline]
    pub(crate) fn lines_slice(&self) -> Option<&[LayoutLine]> {
        match self {
            Self::Empty | Self::Single(_) => None,
            Self::Small(small) => Some(&small.lines),
            Self::Large { lines, .. } => Some(lines),
        }
    }

    #[inline]
    pub(crate) fn slices_mut(&mut self) -> Option<(&mut [LayoutLine], &mut [LineRun])> {
        match self {
            Self::Empty | Self::Single(_) => None,
            Self::Small(small) => Some((&mut small.lines, &mut small.runs)),
            Self::Large { lines, runs } => Some((lines, runs)),
        }
    }

    #[inline]
    pub(crate) fn partition_point_lines(
        &self,
        body_height: f32,
        mut pred: impl FnMut(&LayoutLine) -> bool,
    ) -> usize {
        match self {
            Self::Empty => 0,
            Self::Single(single) => usize::from(pred(&single.line(body_height))),
            Self::Small(small) => small.lines.partition_point(pred),
            Self::Large { lines, .. } => lines.partition_point(pred),
        }
    }

    pub(crate) fn clear(&mut self) {
        match self {
            Self::Small(small) => {
                small.lines.clear();
                small.runs.clear();
            }
            Self::Empty | Self::Single(_) | Self::Large { .. } => *self = Self::Empty,
        }
    }

    pub(crate) fn store(&mut self, lines: &[LayoutLine], runs: &[LineRun], body_height: f32) {
        if lines.is_empty() {
            self.clear();
            return;
        }
        // Keep an already-allocated `Small` box across recycled `LayoutBody`
        // reuse (matching `SmallOne::Many`) so alternating 1-line and 2..4-line
        // texts in a shared layout cache do not free and reallocate it.
        if let Self::Small(small) = self
            && ((lines.len() <= SMALL_MANY_MAX_LEN && runs.len() <= SMALL_MANY_MAX_LEN)
                || small.lines.spilled()
                || small.runs.spilled())
        {
            small.lines.clear();
            small.lines.extend_from_slice(lines);
            small.runs.clear();
            small.runs.extend_from_slice(runs);
            return;
        }
        if lines.len() == 1
            && runs.len() == 1
            && let Some(single) = SingleLineRun::try_from_single(lines[0], runs[0], body_height)
        {
            *self = Self::Single(single);
            return;
        }
        if let Self::Large {
            lines: dst_lines,
            runs: dst_runs,
        } = self
            && dst_lines.len() == lines.len()
            && dst_runs.len() == runs.len()
        {
            dst_lines.copy_from_slice(lines);
            dst_runs.copy_from_slice(runs);
            return;
        }
        if lines.len() <= SMALL_MANY_MAX_LEN && runs.len() <= SMALL_MANY_MAX_LEN {
            let mut small = SmallManyLines::default();
            small.lines.extend_from_slice(lines);
            small.runs.extend_from_slice(runs);
            *self = Self::Small(Box::new(small));
        } else {
            *self = Self::Large {
                lines: Box::from(lines),
                runs: Box::from(runs),
            };
        }
    }

    // Promotes `Single` into `Small` when a single line is justified in place.
    pub(crate) fn promote_many(&mut self, body_height: f32) {
        if let Self::Single(single) = *self {
            let mut small = SmallManyLines::default();
            small.lines.push(single.line(body_height));
            small.runs.push(single.run());
            *self = Self::Small(Box::new(small));
        }
    }

    #[inline]
    pub(crate) fn spilled(&self) -> bool {
        matches!(
            self,
            Self::Small(small) if small.lines.spilled() || small.runs.spilled()
        )
    }

    pub(crate) fn eq_with_height(&self, other: &Self, body_height: f32) -> bool {
        let len = self.len();
        if len != other.len() {
            return false;
        }
        (0..len).all(|index| {
            self.line(index, body_height) == other.line(index, body_height)
                && *self.line_runs(index) == *other.line_runs(index)
        })
    }

    pub(crate) fn give_back_room(&mut self) {
        let Self::Small(small) = self else {
            return;
        };
        if small.lines.spilled() && small.lines.capacity() > small.lines.len().saturating_mul(4) {
            small.lines.shrink_to_fit();
        }
        if small.runs.spilled() && small.runs.capacity() > small.runs.len().saturating_mul(4) {
            small.runs.shrink_to_fit();
        }
    }
}

// Reusable scratch buffers `TextLayouter` populates before committing a
// finished paragraph into `BodyLines`.
#[derive(Default)]
pub(crate) struct BuiltLines {
    pub(crate) lines: Vec<LayoutLine>,
    pub(crate) runs: Vec<LineRun>,
}

impl BuiltLines {
    pub(crate) fn clear(&mut self) {
        self.lines.clear();
        self.runs.clear();
    }

    pub(crate) fn reset_and_reserve(&mut self, lines: usize, runs: usize) {
        self.clear();
        self.lines.reserve(lines);
        self.runs.reserve(runs);
    }

    pub(crate) fn mark_paragraph_ends(&mut self, text: &str) {
        for index in 1..self.lines.len() {
            let starts =
                crate::line_breaker::starts_paragraph(text, self.lines[index].text.start());
            self.lines[index - 1].ends_paragraph = starts;
        }
    }

    pub(crate) fn store_into(&self, dst: &mut BodyLines, body_height: f32) {
        dst.store(&self.lines, &self.runs, body_height);
    }
}
