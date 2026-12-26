use crate::{
    bidi_level::BidiLevel,
    body_lines::RunSlice,
    laid_glyphs::RunGlyphs,
    layout_body::LayoutBody,
    text_layout::{CaretDirection, Cluster, LayoutLine, LineRun, TextLayout, font_units},
    typeface::Typeface,
};

// One cluster of `run` starting at glyph index `at`, plus the next glyph index.
pub(crate) fn cluster_at(
    run: &LineRun,
    glyphs: RunGlyphs<'_>,
    face: &Typeface,
    at: usize,
) -> Option<(Cluster, usize)> {
    let first = glyphs.get(at)?;
    let scale = run.scale(face);
    let space = face.space();
    let mut end = at;
    let mut width = run.spacing;
    while let Some(glyph) = glyphs
        .get(end)
        .filter(|glyph| glyph.cluster == first.cluster)
    {
        width += font_units(glyph.advance) * scale;
        if space == Some(glyph.id()) {
            width += run.word_spacing;
        }
        end += 1;
    }
    Some((
        Cluster {
            offset: first.text_offset(),
            glyphs: at..end,
            width,
        },
        end,
    ))
}

// One cluster of `run` ending immediately before glyph index `end`, plus its start index.
pub(crate) fn cluster_before(
    run: &LineRun,
    glyphs: RunGlyphs<'_>,
    face: &Typeface,
    end: usize,
) -> Option<(Cluster, usize)> {
    if end == 0 {
        return None;
    }
    let last = glyphs.get(end - 1)?;
    let mut start = end - 1;
    while start > 0
        && glyphs
            .get(start - 1)
            .is_some_and(|glyph| glyph.cluster == last.cluster)
    {
        start -= 1;
    }
    let scale = run.scale(face);
    let space = face.space();
    let mut width = run.spacing;
    for index in start..end {
        if let Some(glyph) = glyphs.get(index) {
            width += font_units(glyph.advance) * scale;
            if space == Some(glyph.id()) {
                width += run.word_spacing;
            }
        }
    }
    Some((
        Cluster {
            offset: last.text_offset(),
            glyphs: start..end,
            width,
        },
        start,
    ))
}

// Picks the index of the run in `runs` that owns the caret at `offset` on a
// line with base `line_level`.
pub(crate) fn pick_run_index(
    runs: &[LineRun],
    line_level: BidiLevel,
    offset: usize,
    direction: CaretDirection,
) -> Option<usize> {
    let after = runs
        .iter()
        .position(|run| run.text.start() <= offset && offset < run.text.end());
    let before = runs
        .iter()
        .position(|run| run.text.start() < offset && offset <= run.text.end());
    match (before, after) {
        (Some(before_idx), Some(after_idx)) if runs[before_idx].level != runs[after_idx].level => {
            if (runs[before_idx].level == line_level) == (direction == CaretDirection::Primary) {
                Some(before_idx)
            } else {
                Some(after_idx)
            }
        }
        (_, Some(idx)) | (Some(idx), None) => Some(idx),
        (None, None) => None,
    }
}

struct ActiveRunCursor {
    run_index: usize,
    // For LTR runs: next unread glyph index (`0..=glyph_len`).
    // For RTL runs: count of remaining glyphs from the left (`glyph_len..=0`).
    glyph_pos: usize,
    last_offset: usize,
    before: f32,
}

impl ActiveRunCursor {
    fn for_run(run_index: usize, run: &LineRun, glyph_len: usize) -> Self {
        Self {
            run_index,
            glyph_pos: if run.level.is_rtl() { glyph_len } else { 0 },
            last_offset: 0,
            before: 0.0,
        }
    }
}

fn advance_run_cursor(
    run: &LineRun,
    glyphs: RunGlyphs<'_>,
    face: &Typeface,
    cursor: &mut ActiveRunCursor,
    offset: usize,
) -> f32 {
    if run.level.is_rtl() {
        while cursor.glyph_pos > 0
            && glyphs
                .get(cursor.glyph_pos - 1)
                .is_some_and(|glyph| glyph.text_offset() < offset)
        {
            let Some((cluster, next_end)) = cluster_before(run, glyphs, face, cursor.glyph_pos)
            else {
                break;
            };
            cursor.before += cluster.width;
            cursor.glyph_pos = next_end;
        }
        cursor.last_offset = offset;
        run.right() - cursor.before
    } else {
        while glyphs
            .get(cursor.glyph_pos)
            .is_some_and(|glyph| glyph.text_offset() < offset)
        {
            let Some((cluster, next_at)) = cluster_at(run, glyphs, face, cursor.glyph_pos) else {
                break;
            };
            cursor.before += cluster.width;
            cursor.glyph_pos = next_at;
        }
        cursor.last_offset = offset;
        run.left() + cursor.before
    }
}

// The caret x of `offset` inside `run`, from the line's left edge.
pub(crate) fn caret_in_run(body: &LayoutBody, run: &LineRun, offset: usize) -> f32 {
    if offset <= run.text.start() {
        return if run.level.is_rtl() {
            run.right()
        } else {
            run.left()
        };
    }
    let (glyphs, face) = body.run_glyphs(run);
    let mut cursor = ActiveRunCursor::for_run(0, run, glyphs.len());
    advance_run_cursor(run, glyphs, face, &mut cursor, offset)
}

/// Cursor that resolves caret x positions across a single laid-out line in
/// amortized `O(1)` time per monotonically increasing byte offset (`O(n)`
/// across the whole line with zero heap allocations).
///
/// Created with [`TextLayout::line_caret_cursor`]. Non-monotonic offsets
/// remain exact by resetting the cached run position when an offset moves
/// backwards or crosses into another run.
pub struct LineCaretCursor<'a> {
    body: &'a LayoutBody,
    line: LayoutLine,
    runs: RunSlice<'a>,
    active: Option<ActiveRunCursor>,
}

impl<'a> LineCaretCursor<'a> {
    pub(crate) fn new(layout: &'a TextLayout, line_index: usize) -> Self {
        let body = layout.body.as_ref();
        Self {
            body,
            line: body.line(line_index),
            runs: body.line_runs(line_index),
            active: None,
        }
    }

    /// Caret x position for `offset` on this line using
    /// [`CaretDirection::Primary`], matching
    /// [`TextLayout::horizontal_position_on_line`].
    pub fn position(&mut self, offset: usize) -> f32 {
        self.position_with_direction(offset, CaretDirection::Primary)
    }

    /// Caret x position for `offset` on this line using `direction`, matching
    /// [`TextLayout::horizontal_position`] on this line.
    pub fn position_with_direction(&mut self, offset: usize, direction: CaretDirection) -> f32 {
        let runs: &[LineRun] = &self.runs;
        let Some(run_index) = self.select_run(runs, offset, direction) else {
            return if self.line.level.is_rtl() {
                self.line.right()
            } else {
                self.line.left
            };
        };
        let run = &runs[run_index];
        let x = self.caret_in_run_cached(run_index, run, offset);
        self.line.left + x
    }

    fn select_run(
        &self,
        runs: &[LineRun],
        offset: usize,
        direction: CaretDirection,
    ) -> Option<usize> {
        if let Some(active) = &self.active
            && let Some(run) = runs.get(active.run_index)
        {
            if run.text.start() < offset && offset < run.text.end() {
                return Some(active.run_index);
            }
            if offset == run.text.end()
                && let Some(next) = runs.get(active.run_index + 1)
                && next.text.start() == offset
                && offset < next.text.end()
                && run.level == next.level
            {
                return Some(active.run_index + 1);
            }
        }
        pick_run_index(runs, self.line.level, offset, direction)
    }

    fn caret_in_run_cached(&mut self, run_index: usize, run: &LineRun, offset: usize) -> f32 {
        if offset <= run.text.start() {
            return if run.level.is_rtl() {
                run.right()
            } else {
                run.left()
            };
        }
        let (glyphs, face) = self.body.run_glyphs(run);
        let reset = self
            .active
            .as_ref()
            .is_none_or(|cursor| cursor.run_index != run_index || offset < cursor.last_offset);
        if reset {
            self.active = None;
        }
        let cursor = self
            .active
            .get_or_insert_with(|| ActiveRunCursor::for_run(run_index, run, glyphs.len()));
        advance_run_cursor(run, glyphs, face, cursor, offset)
    }
}
