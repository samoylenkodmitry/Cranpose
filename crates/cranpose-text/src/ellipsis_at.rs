use std::ops::Range;

use crate::{
    layout_options::{TextLayoutOptions, TextOverflow},
    line_breaker::{BreakKind, BreakOpportunity, BrokenLine},
};

// Where a line that does not fit shows an ellipsis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EllipsisAt {
    Start,
    Middle,
    End,
}

// What an ellipsis leaves of its line: the text before `head` and the text
// from `tail`. The text it replaces starts at `replaced`, past the spaces that
// would show between `head` and the ellipsis.
pub(crate) struct EllipsisCut {
    pub(crate) head: usize,
    pub(crate) replaced: usize,
    pub(crate) tail: usize,
}

pub(crate) const ELLIPSIS: &str = "\u{2026}";

// Where the last line, or a line on its own, shows an ellipsis: a start or
// middle ellipsis only on a single line, as Android lays them out; text of
// more lines clips.
pub(crate) fn ellipsis_at(options: &TextLayoutOptions) -> Option<EllipsisAt> {
    match options.overflow {
        TextOverflow::Ellipsis => Some(EllipsisAt::End),
        TextOverflow::StartEllipsis if options.max_lines == 1 => Some(EllipsisAt::Start),
        TextOverflow::MiddleEllipsis if options.max_lines == 1 => Some(EllipsisAt::Middle),
        _ => None,
    }
}

// Makes the last of `lines` that shows, `last`, run to the end of its
// paragraph, the next hard break of `breaks`, over the lines a line limit
// drops, so its ellipsis cuts the paragraph where it stops fitting, as
// Android's StaticLayout treats them as one line.
pub(crate) fn take_rest_of_paragraph(
    lines: &mut [BrokenLine],
    text: &str,
    breaks: &[BreakOpportunity],
    last: usize,
) {
    let Range { start, end } = lines[last].text;
    let later = breaks.partition_point(|opportunity| opportunity.offset < end);
    let end = breaks[later..]
        .iter()
        .find(|opportunity| opportunity.kind == BreakKind::Hard)
        .map_or(text.len(), |opportunity| opportunity.offset);
    lines[last] = BrokenLine::plain(start..end);
}
