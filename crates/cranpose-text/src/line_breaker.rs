use std::ops::Range;

use crate::{
    break_leads::find_break_lead, cluster_widths::ClusterWidths, line_text::paragraph_indent,
};

// A place a line may end: the byte offset where the next line starts, and
// how a line ends there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BreakOpportunity {
    pub(crate) offset: usize,
    pub(crate) kind: BreakKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BreakKind {
    // Between words.
    Soft,
    // After a hard break such as a line feed: a line must end here.
    Hard,
    // Inside a phrase that breaks only where it is wider than a line.
    InsidePhrase,
    // Inside a word, where a line ends as `end` says and grows `width` wider
    // by that. Even breaking adds `penalty` to the score of the line.
    #[cfg_attr(
        not(feature = "hyphenation"),
        expect(dead_code, reason = "only hyphenation breaks words")
    )]
    InsideWord {
        end: LineEnd,
        width: f32,
        penalty: f32,
    },
}

impl BreakKind {
    // How a line that cuts what a break keeps whole ends here, and what that
    // adds to its width; `None` between words.
    fn cut(self) -> Option<(LineEnd, f32)> {
        match self {
            Self::Soft | Self::Hard => None,
            Self::InsidePhrase => Some((LineEnd::Plain, 0.0)),
            Self::InsideWord { end, width, .. } => Some((end, width)),
        }
    }
}

// A line the breaking ended: its text, and what it shows around it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BrokenLine {
    pub(crate) text: Range<usize>,
    pub(crate) end: LineEnd,
}

// Whether a line can show a hyphen that its text does not hold. A build that
// hyphenates nothing leaves out the code for one.
pub(crate) const SHOWS_HYPHENS: bool = cfg!(feature = "hyphenation");

// What a line shows where it ends.
#[cfg_attr(
    not(feature = "hyphenation"),
    expect(dead_code, reason = "only hyphenation shows hyphens")
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineEnd {
    // Its text alone.
    Plain,
    // A hyphen after its text.
    Hyphen,
    // A hyphen in place of the middle dot it ends with: Catalan `l·l`.
    HyphenForMiddleDot,
    // Its text, and its last hyphen again at the start of the next line, as
    // Polish and Slovenian write.
    HyphenAtNextLine,
}

impl BrokenLine {
    pub(crate) fn plain(text: Range<usize>) -> Self {
        Self {
            text,
            end: LineEnd::Plain,
        }
    }
}

// The width the lines of a paragraph wrap at, and the indents of its first
// line and of the others. A line fits when its width plus its indent is at
// most the width, so a hold ends exactly at that sum.
#[derive(Clone, Copy, Debug)]
pub(crate) struct WrapWidths {
    pub(crate) width: f32,
    pub(crate) first_indent: f32,
    pub(crate) rest_indent: f32,
}

// A text to break into lines: its text, the widths of its clusters, the
// widths its lines wrap at, and the most lines that show. Breaking stops
// after the first line past those, which tells that the text overflows them.
#[derive(Clone, Copy)]
pub(crate) struct Wrapping<'a> {
    pub(crate) text: &'a str,
    pub(crate) widths: &'a ClusterWidths,
    pub(crate) wrap: WrapWidths,
    pub(crate) max_lines: usize,
    // Where a line that starts shows a hyphen first, ascending, and how wide.
    pub(crate) repeated_hyphens: &'a [(usize, f32)],
}

impl Wrapping<'_> {
    // The room a line starting at `start` leaves before its text: its indent
    // and the hyphen it repeats.
    pub(crate) fn indent(&self, start: usize) -> f32 {
        let indent = paragraph_indent(
            self.text,
            start,
            self.wrap.first_indent,
            self.wrap.rest_indent,
        );
        if !SHOWS_HYPHENS || self.repeated_hyphens.is_empty() {
            return indent;
        }
        indent + self.repeated_hyphen(start)
    }

    // The width of the hyphen that a line starting at `start` repeats. Out of
    // line: few languages repeat one.
    #[inline(never)]
    fn repeated_hyphen(&self, start: usize) -> f32 {
        let hyphens = self.repeated_hyphens;
        let at = hyphens.binary_search_by_key(&start, |&(offset, _)| offset);
        at.map_or(0.0, |at| hyphens[at].1)
    }

    // The indent of a line starting at `start`, and the width of the text
    // before it.
    fn line_start(&self, start: usize) -> (f32, f32) {
        (self.indent(start), self.widths.before(start))
    }

    // The width of the line from `start` to `end` without its trailing
    // whitespace, which hangs past the line's end.
    fn line_width(&self, start: usize, end: usize) -> f32 {
        self.widths.width(start, visible_end(self.text, start, end))
    }

    // The width of the spaces between the words of the line from `start` to
    // `end`.
    pub(crate) fn spaces_width(&self, start: usize, end: usize) -> f32 {
        let line = self.text.get(start..visible_end(self.text, start, end));
        line.unwrap_or_default()
            .match_indices(' ')
            .map(|(at, space)| self.widths.width(start + at, start + at + space.len()))
            .sum()
    }

    // Greedy line breaking from `start` through `breaks`: each line takes as
    // many words as fit its wrap width, and a word wider than that breaks at
    // a hyphenation point or between clusters, one at least per line, as
    // Android's greedy breaker does. Appends the lines it ends, up to the
    // first past the most that show, and returns where the unfinished last
    // line starts. Out of line: its loop needs the registers of a function of
    // its own.
    #[inline(never)]
    fn greedy(
        &self,
        mut start: usize,
        breaks: &[BreakOpportunity],
        lines: &mut Vec<BrokenLine>,
    ) -> usize {
        let mut index = 0;
        loop {
            let (indent, before) = self.line_start(start);
            let mut fit = None;
            let ended = loop {
                let Some(&opportunity) = breaks.get(index) else {
                    return start;
                };
                let visible = visible_end(self.text, start, opportunity.offset);
                if self.widths.before(visible) - before + indent > self.wrap.width {
                    break match fit {
                        Some(end) => BrokenLine::plain(start..end),
                        None => self.cut_word(start, &breaks[..index], opportunity.offset, indent),
                    };
                }
                index += 1;
                match opportunity.kind {
                    BreakKind::Hard => break BrokenLine::plain(start..opportunity.offset),
                    BreakKind::Soft => fit = Some(opportunity.offset),
                    BreakKind::InsidePhrase | BreakKind::InsideWord { .. } => {}
                }
            };
            start = ended.text.end;
            lines.push(ended);
            if self.overflows(lines) {
                return start;
            }
        }
    }

    // The line from `start`, `indent` in, inside a word that does not fit
    // before `end`: up to the last break inside it in `passed` that fits,
    // else up to the last cluster that fits, one cluster at least.
    fn cut_word(
        &self,
        start: usize,
        passed: &[BreakOpportunity],
        end: usize,
        indent: f32,
    ) -> BrokenLine {
        let inside = passed
            .iter()
            .rev()
            .take_while(|opportunity| opportunity.offset > start)
            .find_map(|opportunity| {
                let (end, added) = opportunity.kind.cut()?;
                let width = self.widths.width(start, opportunity.offset) + added;
                (width + indent <= self.wrap.width).then_some(BrokenLine {
                    text: start..opportunity.offset,
                    end,
                })
            });
        if let Some(line) = inside {
            return line;
        }
        let cut = self
            .widths
            .last_fitting(start, end, indent, self.wrap.width);
        let cut = if cut > start {
            cut
        } else {
            self.widths.next_boundary(start).unwrap_or(end)
        };
        BrokenLine::plain(start..cut)
    }

    // The wrap widths from `.0` up to but not including `.1` at which greedy
    // breaking through `breaks` ends `line` where it does: it still fits,
    // and no later place the breaking would end it at fits. Each is the sum
    // a fit compares with the width. A line that does not fit is the one
    // cluster the breaking takes at any narrower width.
    pub(crate) fn greedy_limits(
        &self,
        line: &BrokenLine,
        breaks: &[BreakOpportunity],
    ) -> (f32, f32) {
        let Range { start, end } = line.text;
        let at = breaks.partition_point(|opportunity| opportunity.offset < end);
        let ended_at = breaks
            .get(at)
            .filter(|opportunity| opportunity.offset == end)
            .map(|opportunity| opportunity.kind);
        let later = breaks.get(at + 1..).unwrap_or_default();
        let cut = ended_at.and_then(BreakKind::cut);
        let (fits, next) = match (line.end, ended_at) {
            _ if cut.is_some_and(|(end, _)| end == line.end) => {
                let added = cut.map_or(0.0, |(_, added)| added);
                (
                    self.widths.width(start, end) + added,
                    self.next_word_fits(start, later),
                )
            }
            (LineEnd::Plain, Some(BreakKind::Soft)) => {
                let next = later
                    .iter()
                    .find(|opportunity| opportunity.kind.cut().is_none())
                    .map_or(f32::INFINITY, |opportunity| {
                        self.line_width(start, opportunity.offset)
                    });
                (self.line_width(start, end), next)
            }
            (LineEnd::Plain, Some(BreakKind::Hard)) => (self.line_width(start, end), f32::INFINITY),
            _ if end == self.text.len() => (self.line_width(start, end), f32::INFINITY),
            _ => self.cut_limits(line.text.clone(), breaks),
        };
        let indent = self.indent(start);
        let fits = fits + indent;
        let fits = if fits <= self.wrap.width {
            fits
        } else {
            f32::NEG_INFINITY
        };
        (fits, next + indent)
    }

    // The limits of a line that cuts a word between clusters: the cut moves
    // once one more cluster fits, or a hyphenation point of the word does.
    fn cut_limits(
        &self,
        Range { start, end }: Range<usize>,
        breaks: &[BreakOpportunity],
    ) -> (f32, f32) {
        let fitting = |offset| self.widths.width(start, offset);
        let first = breaks.partition_point(|opportunity| opportunity.offset <= start);
        let cluster = self
            .widths
            .next_boundary(end)
            .map_or(f32::INFINITY, fitting);
        (
            fitting(end),
            cluster.min(self.next_word_fits(start, &breaks[first..])),
        )
    }

    // The narrowest width the line from `start` takes ending at one of
    // `breaks` up to and with the next end between words.
    fn next_word_fits(&self, start: usize, breaks: &[BreakOpportunity]) -> f32 {
        let words = breaks
            .iter()
            .position(|opportunity| opportunity.kind.cut().is_none())
            .map_or(breaks.len(), |index| index + 1);
        breaks[..words]
            .iter()
            .map(|opportunity| match opportunity.kind.cut() {
                Some((_, added)) => self.widths.width(start, opportunity.offset) + added,
                None => self.line_width(start, opportunity.offset),
            })
            .fold(f32::INFINITY, f32::min)
    }

    // Whether `lines` are more than show.
    pub(crate) fn overflows(&self, lines: &[BrokenLine]) -> bool {
        lines.len() > self.max_lines
    }

    // Ends `lines` with the line from `start` to the end of the text, and an
    // empty line after a final hard break, so an empty text has one line;
    // lines that overflow end as they are.
    pub(crate) fn finish(
        &self,
        start: usize,
        breaks: &[BreakOpportunity],
        lines: &mut Vec<BrokenLine>,
    ) {
        if self.overflows(lines) {
            return;
        }
        let ends_with_break = breaks
            .last()
            .is_some_and(|opportunity| opportunity.kind == BreakKind::Hard);
        if start < self.text.len() || lines.is_empty() || ends_with_break {
            lines.push(BrokenLine::plain(start..self.text.len()));
        }
    }
}

// Greedy line breaking of the text into `lines`.
pub(crate) fn break_lines(
    wrapping: &Wrapping<'_>,
    breaks: &[BreakOpportunity],
    lines: &mut Vec<BrokenLine>,
) {
    lines.clear();
    let start = wrapping.greedy(0, breaks, lines);
    wrapping.finish(start, breaks, lines);
}

// Whether `text` holds a hard line break, found by the first byte of each,
// which in UTF-8 starts no other character it is not part of.
pub(crate) fn has_hard_break(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(found) = find_break_lead(bytes, at) {
        if matches!(
            &bytes[found..],
            [b'\n' | b'\r' | 0x0B | 0x0C, ..] | [0xC2, 0x85, ..] | [0xE2, 0x80, 0xA8 | 0xA9, ..]
        ) {
            return true;
        }
        at = found + 1;
    }
    false
}

// Whether `offset` starts a paragraph: the text's start, or just after a hard
// break. Out of line, so that all who ask share one copy.
#[inline(never)]
pub(crate) fn starts_paragraph(text: &str, offset: usize) -> bool {
    text.get(..offset)
        .and_then(|before| before.chars().next_back())
        .is_none_or(hard_break)
}

// The end of the text from `start` to `end` before its trailing whitespace.
pub(crate) fn visible_end(text: &str, start: usize, end: usize) -> usize {
    let Some(part) = text.get(start..end) else {
        return end;
    };
    // Most words end in a visible ASCII character, which no whitespace is, with
    // one space behind it or none.
    let visible = |byte: u8| byte > b' ' && byte.is_ascii();
    match *part.as_bytes() {
        [.., last] if visible(last) => return end,
        [.., last, b' '] if visible(last) => return end - 1,
        _ => {}
    }
    start + part.trim_end().len()
}

// The characters after which UAX #14 ends a line: the classes BK, CR, LF and
// NL.
pub(crate) fn hard_break(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}
