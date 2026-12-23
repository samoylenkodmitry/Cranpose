use std::ops::Range;

use crate::{
    cluster_widths::ClusterWidths,
    layout_options::{TextLayoutOptions, TextOverflow},
    line_breaker::{BreakKind, BreakOpportunity, BrokenLine, visible_end},
    line_hold::end_ellipsis_hold,
    line_text::LineText,
    text_layout::WidthRange,
};

// Where a line that does not fit shows an ellipsis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EllipsisAt {
    Start,
    Middle,
    End,
}

impl EllipsisAt {
    // The cut of `line` of `text`, whose clusters are `widths` wide, for an
    // ellipsis of `width` here. Narrows `hold`, the widths that keep the
    // layout, to those that keep the cut of an end ellipsis.
    pub(crate) fn cut(
        self,
        (text, line): (&str, &LineText),
        width: f32,
        widths: &ClusterWidths,
        hold: &mut Option<WidthRange>,
    ) -> EllipsisCut {
        let (start, visible) = (line.range.start, line.visible);
        let room = (line.width - line.indent - width).max(0.0);
        match self {
            Self::End => {
                let edge = width + line.indent;
                let cut = widths.last_fitting(start, visible, edge, line.width);
                if let Some(hold) = hold {
                    let kept = end_ellipsis_hold(widths, text, line, cut, edge);
                    hold.narrow(kept.min, kept.max);
                }
                EllipsisCut {
                    head: visible_end(text, start, cut),
                    replaced: cut,
                    tail: line.range.end,
                }
            }
            Self::Start => {
                *hold = None;
                EllipsisCut {
                    head: start,
                    replaced: start,
                    tail: widths.first_fitting(start, visible, room),
                }
            }
            Self::Middle => {
                // The end takes up to half the room and the start the rest,
                // as Android cuts a middle ellipsis.
                *hold = None;
                let tail = widths.first_fitting(start, visible, room / 2.0);
                let used = widths.width(tail, visible);
                let head = widths.last_fitting(start, tail, 0.0, room - used);
                EllipsisCut {
                    head,
                    replaced: head,
                    tail,
                }
            }
        }
    }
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
