use std::{
    ops::Deref,
    sync::atomic::{AtomicU8, Ordering},
};

use smallvec::SmallVec;

use crate::{
    bidi_level::BidiLevel,
    index_range::IndexRange,
    line_flags::LineFlags,
    paragraph::TextAlign,
    text_layout::{LayoutLine, LineRun, WidthRange},
    typeface::Typeface,
};

// Cold per-body fields that are absent or derivable for single-line unwrapped
// layouts, stored inline inside `SmallManyLines`, `LargeLines`, or
// `SingleWithExtras` so multi-line layouts pay zero extra heap allocations.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LayoutBodyExtras {
    pub(crate) hold: Option<WidthRange>,
    pub(crate) line_width: Option<f32>,
    pub(crate) shaped: Option<u32>,
    pub(crate) synthesized_bold: Option<f32>,
    // Typefaces when a paragraph uses two or more faces; single-face
    // paragraphs keep their face inline in `LayoutBody::first_face`.
    pub(crate) faces: Vec<Typeface>,
}

impl LayoutBodyExtras {
    pub(crate) fn is_empty(&self) -> bool {
        self.hold.is_none()
            && self.line_width.is_none()
            && self.shaped.is_none()
            && self.synthesized_bold.is_none()
            && self.faces.is_empty()
    }
}

// Fields on `LayoutBody` that a single-line, single-run paragraph shares with
// its line and run instead of repeating inside `SingleLineRun`.
#[derive(Clone, Copy)]
pub(crate) struct SingleLineContext {
    pub(crate) height: f32,
    pub(crate) widest: f32,
    pub(crate) glyph_len: usize,
}

// Bit 7 of `SingleLineRun::flags_and_rtl`: `LineFlags` only uses bits 0..=4.
const SINGLE_RTL_BIT: u8 = 1 << 7;

// Compact inline form for the common single-line, single-run paragraph without
// extra letter/word spacing, baseline shift, horizontal run offset, indent or
// justification stretch: 16 B so `BodyLines` keeps `meta: u16` + `id: u32`
// inline within 24 B.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SingleLineRun {
    pub(crate) size: f32,
    pub(crate) baseline: f32,
    pub(crate) left: f32,
    text_end: u16,
    trailing_spaces: u8,
    flags_and_rtl: u8,
}

const _: () = assert!(
    size_of::<SingleLineRun>() <= 16,
    "SingleLineRun stays at most 16 B"
);

fn is_compact_line(line: &LayoutLine, ctx: SingleLineContext) -> bool {
    line.text.start() == 0
        && line.runs == IndexRange::from(0..1)
        && line.top.to_bits() == 0
        && line.bottom.to_bits() == ctx.height.to_bits()
        && line.width.to_bits() == ctx.widest.to_bits()
        && line.indent.to_bits() == 0
        && line.stretch.to_bits() == 0
}

fn is_compact_run(line: &LayoutLine, run: &LineRun, ctx: SingleLineContext) -> bool {
    line.text == run.text
        && run.glyphs.start() == 0
        && run.glyphs.end() == ctx.glyph_len
        && run.face == 0
        && line.width.to_bits() == run.width.to_bits()
        && line.level == run.level
        && run.spacing.to_bits() == 0
        && run.word_spacing.to_bits() == 0
        && run.baseline_shift.to_bits() == 0
        && run.x.to_bits() == 0
        && run.shift.to_bits() == 0
        && run.spaces == 0
}

impl SingleLineRun {
    fn try_from_single(line: LayoutLine, run: LineRun, ctx: SingleLineContext) -> Option<Self> {
        let text_end = u16::try_from(line.text.end()).ok()?;
        let trailing = line.text.end().checked_sub(line.visible_end as usize)?;
        let trailing_spaces = u8::try_from(trailing).ok()?;
        if line.level.value() > 1
            || !is_compact_line(&line, ctx)
            || !is_compact_run(&line, &run, ctx)
        {
            return None;
        }
        let raw_flags = line.flags.to_raw();
        debug_assert_eq!(
            raw_flags & SINGLE_RTL_BIT,
            0,
            "LineFlags does not use SINGLE_RTL_BIT"
        );
        let flags_and_rtl = raw_flags
            | if line.level.is_rtl() {
                SINGLE_RTL_BIT
            } else {
                0
            };
        Some(Self {
            size: run.size,
            baseline: line.baseline,
            left: line.left,
            text_end,
            trailing_spaces,
            flags_and_rtl,
        })
    }

    #[inline]
    fn level(self) -> BidiLevel {
        if (self.flags_and_rtl & SINGLE_RTL_BIT) != 0 {
            BidiLevel::RTL
        } else {
            BidiLevel::LTR
        }
    }

    #[inline]
    fn flags(self) -> LineFlags {
        LineFlags::from_raw(self.flags_and_rtl & !SINGLE_RTL_BIT)
    }

    #[inline]
    pub(crate) fn line(self, height: f32, widest: f32) -> LayoutLine {
        LayoutLine {
            text: IndexRange::from(0..usize::from(self.text_end)),
            visible_end: u32::from(self.text_end - u16::from(self.trailing_spaces)),
            runs: IndexRange::from(0..1),
            top: 0.0,
            baseline: self.baseline,
            bottom: height,
            left: self.left,
            indent: 0.0,
            width: widest,
            stretch: 0.0,
            level: self.level(),
            flags: self.flags(),
        }
    }

    #[inline]
    pub(crate) fn run(self, ctx: SingleLineContext) -> LineRun {
        LineRun {
            text: IndexRange::from(0..usize::from(self.text_end)),
            glyphs: IndexRange::from(0..ctx.glyph_len),
            face: 0,
            size: self.size,
            spacing: 0.0,
            spaces: 0,
            word_spacing: 0.0,
            baseline_shift: 0.0,
            level: self.level(),
            x: 0.0,
            width: ctx.widest,
            shift: 0.0,
        }
    }
}

const SMALL_MANY_MAX_LEN: usize = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SingleWithExtras {
    pub(crate) single: Option<SingleLineRun>,
    pub(crate) extras: LayoutBodyExtras,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SmallManyLines {
    pub(crate) lines: SmallVec<[LayoutLine; SMALL_MANY_MAX_LEN]>,
    pub(crate) runs: SmallVec<[LineRun; SMALL_MANY_MAX_LEN]>,
    pub(crate) extras: LayoutBodyExtras,
}

// Paragraphs with 1 or 2 runs per line pack each line beside its runs in one
// boxed slice so `Large` needs only 2 allocations total (including `extras`),
// matching unboxed separate slices.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LargeStorage {
    Paired(Box<[(LayoutLine, LineRun)]>),
    PairedTwo(Box<[(LayoutLine, [LineRun; 2])]>),
    Separate {
        lines: Box<[LayoutLine]>,
        runs: Box<[LineRun]>,
    },
}

fn build_large_storage(lines: &[LayoutLine], runs: &[LineRun]) -> LargeStorage {
    if can_pair_lines_and_runs(lines, runs) {
        LargeStorage::Paired(
            lines
                .iter()
                .copied()
                .zip(runs.iter().copied())
                .collect::<Box<[_]>>(),
        )
    } else if lines.iter().all(|line| line.runs.range().len() <= 2) {
        let empty = empty_line_run();
        LargeStorage::PairedTwo(
            lines
                .iter()
                .copied()
                .map(|line| {
                    let range = line.runs.range();
                    let pair = match &runs[range] {
                        [a, b] => [*a, *b],
                        [a] => [*a, empty],
                        _ => [empty, empty],
                    };
                    (line, pair)
                })
                .collect::<Box<[_]>>(),
        )
    } else {
        LargeStorage::Separate {
            lines: Box::from(lines),
            runs: Box::from(runs),
        }
    }
}

fn empty_line_run() -> LineRun {
    LineRun {
        text: IndexRange::from(0..0),
        glyphs: IndexRange::from(0..0),
        face: 0,
        size: 0.0,
        spacing: 0.0,
        spaces: 0,
        word_spacing: 0.0,
        baseline_shift: 0.0,
        level: BidiLevel::LTR,
        x: 0.0,
        width: 0.0,
        shift: 0.0,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LargeLines {
    pub(crate) storage: LargeStorage,
    pub(crate) extras: LayoutBodyExtras,
}

// A line's runs borrowed as a slice: inline value for `Single`/`Paired`,
// borrowed slice for `Small` and `Large::Separate`.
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

// Inline single-line storage (`Single`), boxed single-line-with-extras
// (`SingleExtra`), single-box reusable buffer (`Small`) for short wrapped
// texts (2..=4 lines), and boxed slices (`Large`) for longer paragraphs.
// Holds `LayoutBodyExtras` inline in every boxed variant plus 2 bytes of
// `LayoutBody` metadata (`flags` + `InkReach`) and a 1-byte `cache_refs`
// counter in the padding between the discriminant and `meta`; fits in 24 B.
//
// `cache_refs` tracks live `CachedBody` handles in shared layout caches.
// In-place variant replacements (`extras_mut`, `clear`, `store`,
// `promote_many`) reset it to `0` only because `&mut BodyLines` requires
// exclusive ownership via `Arc::get_mut`, when no `CachedBody` can exist.
#[derive(Debug)]
pub(crate) enum BodyLines {
    Empty {
        cache_refs: AtomicU8,
        meta: u16,
        id: u32,
    },
    Single {
        cache_refs: AtomicU8,
        meta: u16,
        id: u32,
        single: SingleLineRun,
    },
    SingleExtra {
        cache_refs: AtomicU8,
        meta: u16,
        id: u32,
        extra: Box<SingleWithExtras>,
    },
    Small {
        cache_refs: AtomicU8,
        meta: u16,
        id: u32,
        small: Box<SmallManyLines>,
    },
    Large {
        cache_refs: AtomicU8,
        meta: u16,
        id: u32,
        large: Box<LargeLines>,
    },
}

const _: () = assert!(size_of::<BodyLines>() <= 24, "BodyLines stays at most 24 B");

impl Default for BodyLines {
    #[inline]
    fn default() -> Self {
        Self::Empty {
            cache_refs: AtomicU8::new(0),
            meta: 0,
            id: 0,
        }
    }
}

macro_rules! body_cache_refs {
    ($lines:expr) => {
        match $lines {
            BodyLines::Empty { cache_refs, .. }
            | BodyLines::Single { cache_refs, .. }
            | BodyLines::SingleExtra { cache_refs, .. }
            | BodyLines::Small { cache_refs, .. }
            | BodyLines::Large { cache_refs, .. } => cache_refs,
        }
    };
}

macro_rules! body_meta {
    ($lines:expr) => {
        match $lines {
            BodyLines::Empty { meta, .. }
            | BodyLines::Single { meta, .. }
            | BodyLines::SingleExtra { meta, .. }
            | BodyLines::Small { meta, .. }
            | BodyLines::Large { meta, .. } => meta,
        }
    };
}

macro_rules! body_id {
    ($lines:expr) => {
        match $lines {
            BodyLines::Empty { id, .. }
            | BodyLines::Single { id, .. }
            | BodyLines::SingleExtra { id, .. }
            | BodyLines::Small { id, .. }
            | BodyLines::Large { id, .. } => id,
        }
    };
}

impl Clone for BodyLines {
    fn clone(&self) -> Self {
        match self {
            Self::Empty { meta, id, .. } => Self::Empty {
                cache_refs: AtomicU8::new(0),
                meta: *meta,
                id: *id,
            },
            Self::Single {
                meta, id, single, ..
            } => Self::Single {
                cache_refs: AtomicU8::new(0),
                meta: *meta,
                id: *id,
                single: *single,
            },
            Self::SingleExtra {
                meta, id, extra, ..
            } if extra.extras.is_empty() => extra.single.map_or(
                Self::Empty {
                    cache_refs: AtomicU8::new(0),
                    meta: *meta,
                    id: *id,
                },
                |single| Self::Single {
                    cache_refs: AtomicU8::new(0),
                    meta: *meta,
                    id: *id,
                    single,
                },
            ),
            Self::SingleExtra {
                meta, id, extra, ..
            } => Self::SingleExtra {
                cache_refs: AtomicU8::new(0),
                meta: *meta,
                id: *id,
                extra: extra.clone(),
            },
            Self::Small {
                meta, id, small, ..
            } => Self::Small {
                cache_refs: AtomicU8::new(0),
                meta: *meta,
                id: *id,
                small: small.clone(),
            },
            Self::Large {
                meta, id, large, ..
            } => Self::Large {
                cache_refs: AtomicU8::new(0),
                meta: *meta,
                id: *id,
                large: large.clone(),
            },
        }
    }
}

fn can_pair_lines_and_runs(lines: &[LayoutLine], runs: &[LineRun]) -> bool {
    lines.len() == runs.len()
        && lines
            .iter()
            .enumerate()
            .all(|(index, line)| line.runs == IndexRange::from(index..(index + 1)))
}

impl BodyLines {
    #[inline]
    pub(crate) fn increment_cache_refs(&self) {
        body_cache_refs!(self).fetch_add(1, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn decrement_cache_refs(&self) {
        body_cache_refs!(self).fetch_sub(1, Ordering::Relaxed);
    }

    #[inline]
    pub(crate) fn is_in_shared_cache(&self) -> bool {
        body_cache_refs!(self).load(Ordering::Relaxed) != 0
    }

    #[inline]
    fn assert_unshared_cache_refs(&self) {
        debug_assert_eq!(
            body_cache_refs!(self).load(Ordering::Relaxed),
            0,
            "mutating BodyLines requires exclusive ownership with no CachedBody handles"
        );
    }

    #[inline]
    pub(crate) fn meta(&self) -> u16 {
        *body_meta!(self)
    }

    #[inline]
    pub(crate) fn set_meta(&mut self, meta: u16) {
        *body_meta!(self) = meta;
    }

    #[inline]
    pub(crate) fn id(&self) -> u32 {
        *body_id!(self)
    }

    #[inline]
    pub(crate) fn set_id(&mut self, id: u32) {
        *body_id!(self) = id;
    }

    #[inline]
    pub(crate) fn extras(&self) -> Option<&LayoutBodyExtras> {
        match self {
            Self::Empty { .. } | Self::Single { .. } => None,
            Self::SingleExtra { extra, .. } => Some(&extra.extras),
            Self::Small { small, .. } => Some(&small.extras),
            Self::Large { large, .. } => Some(&large.extras),
        }
    }

    #[inline]
    pub(crate) fn extras_mut_if_present(&mut self) -> Option<&mut LayoutBodyExtras> {
        match self {
            Self::Empty { .. } | Self::Single { .. } => None,
            Self::SingleExtra { extra, .. } => Some(&mut extra.extras),
            Self::Small { small, .. } => Some(&mut small.extras),
            Self::Large { large, .. } => Some(&mut large.extras),
        }
    }

    #[inline]
    pub(crate) fn extras_mut(&mut self) -> &mut LayoutBodyExtras {
        self.assert_unshared_cache_refs();
        match self {
            Self::Empty { meta, id, .. } => {
                let (meta, id) = (*meta, *id);
                *self = Self::SingleExtra {
                    cache_refs: AtomicU8::new(0),
                    meta,
                    id,
                    extra: Box::default(),
                };
                let Self::SingleExtra { extra, .. } = self else {
                    unreachable!("just set to SingleExtra");
                };
                &mut extra.extras
            }
            Self::Single {
                meta, id, single, ..
            } => {
                let (meta, id, single) = (*meta, *id, *single);
                *self = Self::SingleExtra {
                    cache_refs: AtomicU8::new(0),
                    meta,
                    id,
                    extra: Box::new(SingleWithExtras {
                        single: Some(single),
                        extras: LayoutBodyExtras::default(),
                    }),
                };
                let Self::SingleExtra { extra, .. } = self else {
                    unreachable!("just set to SingleExtra");
                };
                &mut extra.extras
            }
            Self::SingleExtra { extra, .. } => &mut extra.extras,
            Self::Small { small, .. } => &mut small.extras,
            Self::Large { large, .. } => &mut large.extras,
        }
    }

    #[inline]
    pub(crate) fn single(&self) -> Option<SingleLineRun> {
        match self {
            Self::Single { single, .. } => Some(*single),
            Self::SingleExtra { extra, .. } => extra.single,
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn single_mut(&mut self) -> Option<&mut SingleLineRun> {
        match self {
            Self::Single { single, .. } => Some(single),
            Self::SingleExtra { extra, .. } => extra.single.as_mut(),
            _ => None,
        }
    }

    #[inline]
    pub(crate) fn is_single(&self) -> bool {
        matches!(self, Self::Single { .. })
    }

    #[inline]
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Empty { .. } => 0,
            Self::Single { .. } => 1,
            Self::SingleExtra { extra, .. } => usize::from(extra.single.is_some()),
            Self::Small { small, .. } => small.lines.len(),
            Self::Large { large, .. } => match &large.storage {
                LargeStorage::Paired(pairs) => pairs.len(),
                LargeStorage::PairedTwo(pairs) => pairs.len(),
                LargeStorage::Separate { lines, .. } => lines.len(),
            },
        }
    }

    #[inline]
    pub(crate) fn line(&self, index: usize, height: f32, widest: f32) -> LayoutLine {
        match self {
            Self::Single { single, .. } => {
                debug_assert_eq!(index, 0, "single-line layout has only index 0");
                single.line(height, widest)
            }
            Self::SingleExtra { extra, .. } => {
                debug_assert_eq!(index, 0, "single-line layout has only index 0");
                extra
                    .single
                    .expect("line index out of bounds for empty layout")
                    .line(height, widest)
            }
            Self::Small { small, .. } => small.lines[index],
            Self::Large { large, .. } => match &large.storage {
                LargeStorage::Paired(pairs) => pairs[index].0,
                LargeStorage::PairedTwo(pairs) => pairs[index].0,
                LargeStorage::Separate { lines, .. } => lines[index],
            },
            Self::Empty { .. } => panic!("line index {index} out of bounds for empty layout"),
        }
    }

    // The baseline of line `index`, read where it is: a line copied for one
    // field costs more than the field.
    #[inline]
    pub(crate) fn baseline(&self, index: usize) -> f32 {
        match self {
            Self::Single { single, .. } => single.baseline,
            Self::Small { small, .. } => small.lines[index].baseline,
            _ => self.line(index, 0.0, 0.0).baseline,
        }
    }

    // The baselines of the first and the last line.
    #[inline]
    pub(crate) fn baselines(&self) -> (f32, f32) {
        match self {
            Self::Single { single, .. } => (single.baseline, single.baseline),
            _ => (self.baseline(0), self.baseline(self.len() - 1)),
        }
    }

    #[inline]
    pub(crate) fn line_runs(&self, index: usize, ctx: SingleLineContext) -> RunSlice<'_> {
        match self {
            Self::Single { single, .. } => {
                debug_assert_eq!(index, 0, "single-line layout has only index 0");
                RunSlice::One(single.run(ctx))
            }
            Self::SingleExtra { extra, .. } => {
                debug_assert_eq!(index, 0, "single-line layout has only index 0");
                RunSlice::One(
                    extra
                        .single
                        .expect("line index out of bounds for empty layout")
                        .run(ctx),
                )
            }
            Self::Small { small, .. } => {
                let range = small.lines[index].runs.range();
                RunSlice::Slice(&small.runs[range])
            }
            Self::Large { large, .. } => match &large.storage {
                LargeStorage::Paired(pairs) => RunSlice::One(pairs[index].1),
                LargeStorage::PairedTwo(pairs) => {
                    let (line, runs) = &pairs[index];
                    RunSlice::Slice(&runs[..line.runs.range().len()])
                }
                LargeStorage::Separate { lines, runs } => {
                    let range = lines[index].runs.range();
                    RunSlice::Slice(&runs[range])
                }
            },
            Self::Empty { .. } => panic!("line index {index} out of bounds for empty layout"),
        }
    }

    #[inline]
    pub(crate) fn any_many_line(&self, mut pred: impl FnMut(&LayoutLine) -> bool) -> bool {
        match self {
            Self::Empty { .. } | Self::Single { .. } | Self::SingleExtra { .. } => false,
            Self::Small { small, .. } => small.lines.iter().any(pred),
            Self::Large { large, .. } => match &large.storage {
                LargeStorage::Paired(pairs) => pairs.iter().any(|(line, _)| pred(line)),
                LargeStorage::PairedTwo(pairs) => pairs.iter().any(|(line, _)| pred(line)),
                LargeStorage::Separate { lines, .. } => lines.iter().any(pred),
            },
        }
    }

    // Notes how each line aligns in its own paragraph, for lines that are not
    // in the compact form.
    pub(crate) fn set_aligns(&mut self, own: &[TextAlign]) {
        let set = |(line, own): (&mut LayoutLine, &TextAlign)| line.flags.set_align(*own);
        match self {
            Self::Empty { .. } | Self::Single { .. } | Self::SingleExtra { .. } => {}
            Self::Small { small, .. } => small.lines.iter_mut().zip(own).for_each(set),
            Self::Large { large, .. } => match &mut large.storage {
                LargeStorage::Paired(pairs) => {
                    let lines = pairs.iter_mut().map(|(line, _)| line);
                    lines.zip(own).for_each(set);
                }
                LargeStorage::PairedTwo(pairs) => {
                    let lines = pairs.iter_mut().map(|(line, _)| line);
                    lines.zip(own).for_each(set);
                }
                LargeStorage::Separate { lines, .. } => {
                    lines.iter_mut().zip(own).for_each(set);
                }
            },
        }
    }

    #[inline]
    pub(crate) fn line_and_runs_mut(
        &mut self,
        index: usize,
    ) -> Option<(&mut LayoutLine, &mut [LineRun], &[Typeface])> {
        match self {
            Self::Empty { .. } | Self::Single { .. } | Self::SingleExtra { .. } => None,
            Self::Small { small, .. } => {
                let line = &mut small.lines[index];
                let range = line.runs.range();
                let extra_faces = small.extras.faces.as_slice();
                Some((line, &mut small.runs[range], extra_faces))
            }
            Self::Large { large, .. } => {
                let extra_faces = large.extras.faces.as_slice();
                match &mut large.storage {
                    LargeStorage::Paired(pairs) => {
                        let (line, run) = &mut pairs[index];
                        Some((line, std::slice::from_mut(run), extra_faces))
                    }
                    LargeStorage::PairedTwo(pairs) => {
                        let (line, runs) = &mut pairs[index];
                        let count = line.runs.range().len();
                        Some((line, &mut runs[..count], extra_faces))
                    }
                    LargeStorage::Separate { lines, runs } => {
                        let line = &mut lines[index];
                        let range = line.runs.range();
                        Some((line, &mut runs[range], extra_faces))
                    }
                }
            }
        }
    }

    #[inline]
    pub(crate) fn partition_point_lines(
        &self,
        height: f32,
        widest: f32,
        mut pred: impl FnMut(&LayoutLine) -> bool,
    ) -> usize {
        match self {
            Self::Empty { .. } => 0,
            Self::Single { single, .. } => usize::from(pred(&single.line(height, widest))),
            Self::SingleExtra { extra, .. } => extra
                .single
                .map_or(0, |single| usize::from(pred(&single.line(height, widest)))),
            Self::Small { small, .. } => small.lines.partition_point(pred),
            Self::Large { large, .. } => match &large.storage {
                LargeStorage::Paired(pairs) => pairs.partition_point(|(line, _)| pred(line)),
                LargeStorage::PairedTwo(pairs) => pairs.partition_point(|(line, _)| pred(line)),
                LargeStorage::Separate { lines, .. } => lines.partition_point(pred),
            },
        }
    }

    pub(crate) fn clear(&mut self) {
        self.assert_unshared_cache_refs();
        match self {
            Self::Small { small, .. } => {
                small.lines.clear();
                small.runs.clear();
                small.extras = LayoutBodyExtras::default();
            }
            Self::Empty { .. }
            | Self::Single { .. }
            | Self::SingleExtra { .. }
            | Self::Large { .. } => {
                let (meta, id) = (self.meta(), self.id());
                *self = Self::Empty {
                    cache_refs: AtomicU8::new(0),
                    meta,
                    id,
                };
            }
        }
    }

    pub(crate) fn store(&mut self, lines: &[LayoutLine], runs: &[LineRun], ctx: SingleLineContext) {
        self.assert_unshared_cache_refs();
        let extra_faces = self
            .extras_mut_if_present()
            .map_or_else(Vec::new, |extras| std::mem::take(&mut extras.faces));
        if lines.is_empty() {
            self.clear();
            if !extra_faces.is_empty() {
                self.extras_mut().faces = extra_faces;
            }
            return;
        }
        // Keep an already-allocated `Small` box across recycled `LayoutBody`
        // reuse so alternating 1-line and 2..4-line texts do not free and
        // reallocate it.
        if let Self::Small { small, .. } = self
            && ((lines.len() <= SMALL_MANY_MAX_LEN && runs.len() <= SMALL_MANY_MAX_LEN)
                || small.lines.spilled()
                || small.runs.spilled())
        {
            small.lines.clear();
            small.lines.extend_from_slice(lines);
            small.runs.clear();
            small.runs.extend_from_slice(runs);
            small.extras.faces = extra_faces;
            return;
        }
        let (meta, id) = (self.meta(), self.id());
        if lines.len() == 1
            && runs.len() == 1
            && let Some(single) = SingleLineRun::try_from_single(lines[0], runs[0], ctx)
        {
            *self = if extra_faces.is_empty() {
                Self::Single {
                    cache_refs: AtomicU8::new(0),
                    meta,
                    id,
                    single,
                }
            } else {
                Self::SingleExtra {
                    cache_refs: AtomicU8::new(0),
                    meta,
                    id,
                    extra: Box::new(SingleWithExtras {
                        single: Some(single),
                        extras: LayoutBodyExtras {
                            faces: extra_faces,
                            ..LayoutBodyExtras::default()
                        },
                    }),
                }
            };
            return;
        }
        if lines.len() <= SMALL_MANY_MAX_LEN && runs.len() <= SMALL_MANY_MAX_LEN {
            let mut small = SmallManyLines::default();
            small.lines.extend_from_slice(lines);
            small.runs.extend_from_slice(runs);
            small.extras.faces = extra_faces;
            *self = Self::Small {
                cache_refs: AtomicU8::new(0),
                meta,
                id,
                small: Box::new(small),
            };
            return;
        }
        let storage = build_large_storage(lines, runs);
        *self = Self::Large {
            cache_refs: AtomicU8::new(0),
            meta,
            id,
            large: Box::new(LargeLines {
                storage,
                extras: LayoutBodyExtras {
                    faces: extra_faces,
                    ..LayoutBodyExtras::default()
                },
            }),
        };
    }

    // Promotes `Single`/`SingleExtra` into `Small` when a single line is justified in place.
    pub(crate) fn promote_many(&mut self, ctx: SingleLineContext) {
        self.assert_unshared_cache_refs();
        let (meta, id, single, extras) = match std::mem::take(self) {
            Self::Single {
                meta, id, single, ..
            } => (meta, id, single, LayoutBodyExtras::default()),
            Self::SingleExtra {
                meta, id, extra, ..
            } => {
                let Some(single) = extra.single else {
                    *self = Self::SingleExtra {
                        cache_refs: AtomicU8::new(0),
                        meta,
                        id,
                        extra,
                    };
                    return;
                };
                (meta, id, single, extra.extras)
            }
            other => {
                *self = other;
                return;
            }
        };
        let mut small = SmallManyLines {
            extras,
            ..SmallManyLines::default()
        };
        small.lines.push(single.line(ctx.height, ctx.widest));
        small.runs.push(single.run(ctx));
        *self = Self::Small {
            cache_refs: AtomicU8::new(0),
            meta,
            id,
            small: Box::new(small),
        };
    }

    #[inline]
    pub(crate) fn spilled(&self) -> bool {
        let faces_spilled = self
            .extras()
            .is_some_and(|extras| extras.faces.capacity() > extras.faces.len().saturating_mul(4));
        faces_spilled
            || matches!(
                self,
                Self::Small { small, .. } if small.lines.spilled() || small.runs.spilled()
            )
    }

    pub(crate) fn eq_with_context(&self, other: &Self, ctx: SingleLineContext) -> bool {
        let len = self.len();
        if len != other.len() {
            return false;
        }
        (0..len).all(|index| {
            self.line(index, ctx.height, ctx.widest) == other.line(index, ctx.height, ctx.widest)
                && *self.line_runs(index, ctx) == *other.line_runs(index, ctx)
        })
    }

    pub(crate) fn give_back_room(&mut self) {
        if let Some(extras) = self.extras_mut_if_present()
            && extras.faces.capacity() > extras.faces.len().saturating_mul(4)
        {
            extras.faces.shrink_to_fit();
        }
        let Self::Small { small, .. } = self else {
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
            let start = self.lines[index].text.start();
            if !crate::line_breaker::starts_paragraph(text, start) {
                self.lines[index - 1].flags.note_paragraph_goes_on();
            }
        }
    }

    // The width of the widest line where the spaces of justified lines shrink
    // to keep them within `width`.
    pub(crate) fn widest_shrunk(&self, width: f32) -> f32 {
        let shown = |line: &LayoutLine| {
            let most = if line.flags.stretches() {
                width
            } else {
                f32::INFINITY
            };
            (line.width + line.indent).min(most)
        };
        self.lines.iter().map(shown).fold(0.0, f32::max)
    }

    pub(crate) fn store_into(&self, dst: &mut BodyLines, ctx: SingleLineContext) {
        dst.store(&self.lines, &self.runs, ctx);
    }
}
