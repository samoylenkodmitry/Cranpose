use crate::{
    index_range::widen,
    text_layout::{CaretDirection, LineRun, TextLayout},
};

/// Reads the carets of a [`TextLayout`] one after another, such as those of
/// each character of a text field.
///
/// Questions that stay within one run of a line read its glyphs once. The
/// queries of `TextLayout` read them again for each question.
pub struct CaretReader<'a> {
    layout: &'a TextLayout,
    run: Option<(usize, LineRun)>,
    // The clusters of `run` in the order of the text: where the text of each
    // starts, and the width of the clusters up to its end.
    clusters: Vec<(u32, f32)>,
}

impl<'a> CaretReader<'a> {
    /// A reader that has read nothing of `layout` yet.
    pub fn new(layout: &'a TextLayout) -> Self {
        Self {
            layout,
            run: None,
            clusters: Vec::new(),
        }
    }

    /// The x of a caret at `offset` on `line`, as
    /// [`TextLayout::horizontal_position_on_line`] gives it.
    pub fn horizontal_position_on_line(&mut self, line: usize, offset: usize) -> f32 {
        let inside = |(at, run): &(usize, LineRun)| {
            *at == line && run.text.start() < offset && offset < run.text.end()
        };
        let Some(run) = self.run.filter(inside).map(|(_, run)| run).or_else(|| {
            self.layout
                .run_at_caret(line, offset, CaretDirection::Primary)
        }) else {
            return self.layout.horizontal_position_on_line(line, offset);
        };
        if self.run != Some((line, run)) {
            self.read(line, run);
        }
        let before = self
            .clusters
            .partition_point(|&(start, _)| widen(start) < offset);
        let width = before
            .checked_sub(1)
            .map_or(0.0, |last| self.clusters[last].1);
        let from_line = if run.level.is_rtl() {
            run.right() - width
        } else {
            run.left() + width
        };
        self.layout.line_left(line) + from_line
    }

    fn read(&mut self, line: usize, run: LineRun) {
        self.run = Some((line, run));
        self.clusters.clear();
        self.clusters.extend(self.layout.cluster_widths(&run));
        if run.level.is_rtl() {
            self.clusters.reverse();
        }
        let mut end = 0.0;
        for (_, width) in &mut self.clusters {
            end += *width;
            *width = end;
        }
    }
}
