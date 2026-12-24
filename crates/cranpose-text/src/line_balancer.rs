use std::ops::Range;

use crate::{
    layout_input::LayoutInput,
    line_break::LineBreakStrategy,
    line_breaker::{
        BreakKind, BreakOpportunity, BrokenLine, LineEnd, WrapWidths, Wrapping, visible_end,
    },
    paragraph::{Hyphens, TextAlign},
};

// What Android's optimal line breaker adds to the score of a line, beside
// the square of the width the line leaves free.
//
// Each line, in penalties for a hyphen.
const LINE: f32 = 2.0;
// The last line of a paragraph where it may stay short, in penalties of the
// break it starts at.
const LAST_LINE: f32 = 4.0;
// A line whose spaces shrink, in squares of the width it lacks.
const SHRUNK: f32 = 4.0;
// A line wider than its room.
const OVERFULL: f32 = 1e12;
// A break inside a phrase, and one between any two clusters of a word, both
// wider than a line.
const INSIDE_PHRASE: f32 = 1e6;
const BETWEEN_CLUSTERS: f32 = 1e10;
// How far the spaces of a justified line shrink, in their widths.
const SHRINKING: f32 = 1.0 / 3.0;

// The penalty for a hyphen per pixel of the font size: twice the width of a
// paragraph's first line, a quarter of it in justified text.
pub(crate) fn hyphen_penalty(input: &LayoutInput<'_>, wrap: WrapWidths) -> f32 {
    let penalty = 2.0 * (wrap.width - wrap.first_indent);
    if is_justified(input) {
        0.25 * penalty
    } else {
        penalty
    }
}

fn is_justified(input: &LayoutInput<'_>) -> bool {
    input.paragraph.text_align == TextAlign::Justify
}

// Even line breaking, as Android's optimal line breaker does it: each
// paragraph breaks where the scores of its lines add up to the least. Keeps
// its scratch storage from one text to the next.
#[derive(Default)]
pub(crate) struct LineBalancer {
    candidates: Vec<Candidate>,
}

// A place a line of the paragraph may end and the next start: its text
// offset and how a line ends there.
#[derive(Clone, Copy)]
struct Candidate {
    offset: usize,
    end: LineEnd,
    // The width of the text before a line that starts here, and the room the
    // line leaves before its text.
    before: f32,
    indent: f32,
    // The width of the text before the end of what a line that ends here
    // shows.
    ends_at: f32,
    penalty: f32,
    // The least score of the lines up to here, and the candidate the last of
    // them starts at.
    score: f32,
    previous: usize,
}

// How the lines of a paragraph score.
struct Scoring {
    line: f32,
    hyphen_per_size: f32,
    justified: bool,
    last_line_may_stay_short: bool,
}

impl LineBalancer {
    pub(crate) fn balance(
        &mut self,
        input: &LayoutInput<'_>,
        wrapping: &Wrapping<'_>,
        breaks: &[BreakOpportunity],
        lines: &mut Vec<BrokenLine>,
    ) {
        lines.clear();
        let mut start = 0;
        let mut rest = breaks;
        while !rest.is_empty() && !wrapping.overflows(lines) {
            let hard = rest
                .iter()
                .position(|opportunity| opportunity.kind == BreakKind::Hard);
            let (paragraph, next) = rest.split_at(hard.map_or(rest.len(), |at| at + 1));
            let end = paragraph.last().map_or(start, |last| last.offset);
            let scoring = Scoring::of(input, wrapping, start..end);
            self.collect(input, wrapping, &scoring, start, paragraph);
            self.score(wrapping, &scoring);
            self.push_lines(lines);
            (start, rest) = (end, next);
        }
        wrapping.finish(start, breaks, lines);
    }

    // Collects the candidates of the paragraph that starts at `start` and
    // breaks at `breaks`.
    fn collect(
        &mut self,
        input: &LayoutInput<'_>,
        wrapping: &Wrapping<'_>,
        scoring: &Scoring,
        start: usize,
        breaks: &[BreakOpportunity],
    ) {
        let (text, widths, wrap) = (wrapping.text, wrapping.widths, wrapping.wrap);
        let narrowest = wrap.width - wrap.first_indent.max(wrap.rest_indent);
        self.candidates.clear();
        self.push(wrapping, start, LineEnd::Plain, (start, 0.0), 0.0);
        let mut word = start;
        let mut inside = 0;
        for (index, opportunity) in breaks.iter().enumerate() {
            if !matches!(opportunity.kind, BreakKind::Soft | BreakKind::Hard) {
                continue;
            }
            let end = opportunity.offset;
            let visible = visible_end(text, word, end);
            let wide = widths.width(word, visible) > narrowest;
            self.collect_word(wrapping, &breaks[inside..index], word..visible, wide);
            // Android breaks after a hyphen of the text as it hyphenates.
            let penalty =
                if input.paragraph.hyphens == Hyphens::Auto && ends_in_hyphen(text, visible) {
                    scoring.hyphen_per_size * largest_size(input, word..end)
                } else {
                    0.0
                };
            self.push(wrapping, end, LineEnd::Plain, (visible, 0.0), penalty);
            word = end;
            inside = index + 1;
        }
    }

    // Collects the candidates inside `word`: the breaks `inside` it, and with
    // a word that is `wide`, wider than a line, those that only it takes.
    fn collect_word(
        &mut self,
        wrapping: &Wrapping<'_>,
        inside: &[BreakOpportunity],
        word: Range<usize>,
        wide: bool,
    ) {
        let mut at = word.start;
        for opportunity in inside {
            let offset = opportunity.offset;
            if wide {
                self.collect_clusters(wrapping, at..offset);
            }
            match opportunity.kind {
                BreakKind::InsideWord {
                    end,
                    width,
                    penalty,
                } => self.push(wrapping, offset, end, (offset, width), penalty),
                BreakKind::InsidePhrase if wide => {
                    let end = LineEnd::Plain;
                    self.push(wrapping, offset, end, (offset, 0.0), INSIDE_PHRASE);
                }
                BreakKind::InsidePhrase | BreakKind::Soft | BreakKind::Hard => {}
            }
            at = offset;
        }
        if wide {
            self.collect_clusters(wrapping, at..word.end);
        }
    }

    // Collects the cluster boundaries inside `part` of a word.
    fn collect_clusters(&mut self, wrapping: &Wrapping<'_>, part: Range<usize>) {
        let mut at = part.start;
        while let Some(next) = wrapping.widths.next_boundary(at)
            && next < part.end
        {
            let end = LineEnd::Plain;
            self.push(wrapping, next, end, (next, 0.0), BETWEEN_CLUSTERS);
            at = next;
        }
    }

    // Adds the candidate at `offset`, before which a line shows its text up
    // to `visible` and `added` more width.
    fn push(
        &mut self,
        wrapping: &Wrapping<'_>,
        offset: usize,
        end: LineEnd,
        (visible, added): (usize, f32),
        penalty: f32,
    ) {
        self.candidates.push(Candidate {
            offset,
            end,
            before: wrapping.widths.before(offset),
            indent: wrapping.indent(offset),
            ends_at: wrapping.widths.before(visible) + added,
            penalty,
            score: 0.0,
            previous: 0,
        });
    }

    // Finds the lines of the least score up to each candidate.
    fn score(&mut self, wrapping: &Wrapping<'_>, scoring: &Scoring) {
        let width = wrapping.wrap.width;
        let last = self.candidates.len() - 1;
        // A line from any candidate before this one is wider than its room.
        let mut active = 0;
        for index in 1..=last {
            let (before, rest) = self.candidates.split_at_mut(index);
            let end = &mut rest[0];
            let mut best = f32::MAX;
            // The square of the width that a line leaves free, which grows from
            // one candidate to the next.
            let mut hope = 0.0;
            for (from, start) in before.iter().enumerate().skip(active) {
                if start.score + hope >= best {
                    continue;
                }
                let free = width - (end.ends_at - start.before + start.indent);
                let mut score = free * free;
                if free < 0.0 {
                    let shrinks = scoring.justified
                        && index != last
                        && -free < SHRINKING * wrapping.spaces_width(start.offset, end.offset);
                    score = if shrinks { SHRUNK * score } else { OVERFULL };
                    // A hyphen can tip a line over that the rest of its word
                    // keeps within.
                    if end.end == LineEnd::Plain {
                        active = from + 1;
                    }
                } else if index == last && scoring.last_line_may_stay_short {
                    // No floor for the later candidates: one between words has
                    // no penalty.
                    score = LAST_LINE * start.penalty;
                } else {
                    hope = score;
                }
                score += start.score;
                if score <= best {
                    best = score;
                    end.previous = from;
                }
            }
            end.score = best + end.penalty + scoring.line;
        }
    }

    // Adds the lines of the least score up to the last candidate to `lines`.
    fn push_lines(&self, lines: &mut Vec<BrokenLine>) {
        let first = lines.len();
        let mut at = self.candidates.len() - 1;
        while at > 0 {
            let end = &self.candidates[at];
            lines.push(BrokenLine {
                text: self.candidates[end.previous].offset..end.offset,
                end: end.end,
            });
            at = end.previous;
        }
        lines[first..].reverse();
    }
}

impl Scoring {
    // How the lines of the `paragraph` of `input` score.
    fn of(input: &LayoutInput<'_>, wrapping: &Wrapping<'_>, paragraph: Range<usize>) -> Self {
        let hyphen_per_size = hyphen_penalty(input, wrapping.wrap);
        let justified = is_justified(input);
        Self {
            line: if justified {
                0.0
            } else {
                LINE * hyphen_per_size * largest_size(input, paragraph)
            },
            hyphen_per_size,
            justified,
            last_line_may_stay_short: input.paragraph.line_break.strategy()
                != LineBreakStrategy::Balanced,
        }
    }
}

// The largest font size of the text in `part`.
fn largest_size(input: &LayoutInput<'_>, part: Range<usize>) -> f32 {
    let from = input
        .spans
        .partition_point(|span| span.range.end <= part.start);
    input.spans[from..]
        .iter()
        .take_while(|span| span.range.start < part.end)
        .fold(0.0, |size, span| size.max(span.size))
}

// Whether the text before `end` ends in a hyphen after which a word breaks.
fn ends_in_hyphen(text: &str, end: usize) -> bool {
    text.get(..end)
        .is_some_and(|text| text.ends_with(['-', '\u{2010}']))
}
