use crate::{
    bidi_level::BidiLevel,
    index_range::IndexRange,
    line_flags::LineFlags,
    text_layout::{LayoutLine, LineRun},
};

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
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn new(size: f32, baseline: f32, text_end: u16, level: BidiLevel) -> Self {
        Self {
            size,
            baseline,
            left: 0.0,
            text_end,
            trailing_spaces: 0,
            flags_and_rtl: if level.is_rtl() { SINGLE_RTL_BIT } else { 0 },
        }
    }

    pub(crate) fn try_from_single(
        line: LayoutLine,
        run: LineRun,
        ctx: SingleLineContext,
    ) -> Option<Self> {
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

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn level(self) -> BidiLevel {
        if (self.flags_and_rtl & SINGLE_RTL_BIT) != 0 {
            BidiLevel::RTL
        } else {
            BidiLevel::LTR
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn flags(self) -> LineFlags {
        LineFlags::from_raw(self.flags_and_rtl & !SINGLE_RTL_BIT)
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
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

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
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
