//! Lazy grids: a [`LazyColumn`](super::LazyColumn) whose lines hold a row of
//! cells each. The list's measure pass runs over lines; each cell composes
//! and measures as a list item does, at the width of the columns it spans,
//! and a sticky header takes a whole line.

use std::{
    any::Any,
    cell::RefCell,
    convert::Infallible,
    rc::{Rc, Weak},
};

use cranpose_core::NodeId;
use cranpose_foundation::lazy::{
    BeyondItem, LazyGridItemSpanScope, LazyItemRoots, LazyItemSource, LazyListIntervalContent,
    LazyListMeasureResult, LazyListMeasuredItem, LazyListState, SmallOffsetVec,
    measure_lazy_list_with_beyond_bounds_policy, rememberLazyListStateWithPosition,
};
use cranpose_ui_graphics::whole;
use cranpose_ui_layout::{Axis, LinearArrangement, MeasureScope as _};

use super::{
    LazyColumnNode, LazyColumnSpec, LazyFrame, LazyListContentHandle, LazyListItemMeasureInputs,
    LazyListItems, LazyListMeasureContext, LazyRowNode, LazyRowSpec, LazyViewportPlan,
    PaddingValues, RootMeasurements, SubcomposeMeasureScopeImpl, beyond_composition,
    focused_lazy_item, pin_sticky_header, place_focused_lazy_item, request_beyond_items,
    root_measurements,
};
use crate::{composable, modifier::Modifier};

/// How a lazy grid splits its width into columns — Compose's `GridCells`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum GridCells {
    /// This many columns of equal width.
    Fixed(usize),
    /// As many columns as fit at least this many logical pixels wide, which
    /// share the width left over.
    Adaptive(f32),
    /// As many columns as fit exactly this many logical pixels wide; the
    /// width left over stays empty at the end. When not even one fits, one
    /// column takes the whole width.
    FixedSize(f32),
}

impl GridCells {
    /// The number of columns in `available` width with `spacing` between them.
    pub(super) fn columns(self, available: f32, spacing: f32, density: f32) -> usize {
        match self {
            Self::Fixed(columns) => columns.max(1),
            Self::Adaptive(size) | Self::FixedSize(size) => {
                let density = density.max(f32::EPSILON);
                let available = whole::floor(available.max(0.0) * density + 0.5);
                let spacing = whole::floor(spacing.max(0.0) * density + 0.5);
                let size = whole::floor(size.max(0.0) * density + 0.5);
                if size + spacing > 0.0 {
                    (((available + spacing) / (size + spacing)).floor() as usize).max(1)
                } else {
                    1
                }
            }
        }
    }

    /// The widths of `columns` cells in `available` width with `spacing`
    /// between them.
    pub(super) fn sizes(
        self,
        available: f32,
        columns: usize,
        spacing: f32,
        density: f32,
    ) -> CellSizes {
        let sizes = CellSizes::new(available, columns, spacing, density);
        match self {
            Self::FixedSize(size) => sizes.at_most(size),
            Self::Fixed(_) | Self::Adaptive(_) => sizes,
        }
    }
}

/// Options for a [`LazyVerticalGrid`].
#[derive(Clone, Debug, PartialEq)]
pub struct LazyVerticalGridSpec {
    /// How the width splits into columns.
    pub columns: GridCells,
    /// How the lines sit and the space between them.
    pub vertical_arrangement: LinearArrangement,
    /// The space between the cells of a line, in logical pixels.
    pub horizontal_spacing: f32,
    /// Space around the content, as Compose's `contentPadding`.
    pub content_padding: PaddingValues,
    /// Number of items to compose beyond the visible bounds.
    pub beyond_bounds_item_count: usize,
    /// Whether to lay out the lines from bottom to top.
    pub reverse_layout: bool,
}

impl LazyVerticalGridSpec {
    /// A grid of `columns` and no spacing.
    pub fn new(columns: GridCells) -> Self {
        Self {
            columns,
            vertical_arrangement: LinearArrangement::Start,
            horizontal_spacing: 0.0,
            content_padding: PaddingValues::default(),
            beyond_bounds_item_count: LazyColumnSpec::default().beyond_bounds_item_count,
            reverse_layout: false,
        }
    }

    /// `spacing` logical pixels between the lines and between the cells.
    #[must_use]
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.vertical_arrangement = LinearArrangement::SpacedBy(spacing);
        self.horizontal_spacing = spacing;
        self
    }

    /// Sets the space around the content.
    #[must_use]
    pub fn content_padding(mut self, padding: PaddingValues) -> Self {
        self.content_padding = padding;
        self
    }
}

/// Options for a [`LazyHorizontalGrid`].
#[derive(Clone, Debug, PartialEq)]
pub struct LazyHorizontalGridSpec {
    /// How the height splits into rows.
    pub rows: GridCells,
    /// How the lines sit and the space between them.
    pub horizontal_arrangement: LinearArrangement,
    /// The space between the cells of a line, in logical pixels.
    pub vertical_spacing: f32,
    /// Space around the content, as Compose's `contentPadding`.
    pub content_padding: PaddingValues,
    /// Number of items to compose beyond the visible bounds.
    pub beyond_bounds_item_count: usize,
    /// Whether to lay out the lines from end to start.
    pub reverse_layout: bool,
}

impl LazyHorizontalGridSpec {
    /// A grid of `rows` and no spacing.
    pub fn new(rows: GridCells) -> Self {
        Self {
            rows,
            horizontal_arrangement: LinearArrangement::Start,
            vertical_spacing: 0.0,
            content_padding: PaddingValues::default(),
            beyond_bounds_item_count: LazyRowSpec::default().beyond_bounds_item_count,
            reverse_layout: false,
        }
    }

    /// `spacing` logical pixels between the lines and between the cells.
    #[must_use]
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.horizontal_arrangement = LinearArrangement::SpacedBy(spacing);
        self.vertical_spacing = spacing;
        self
    }

    /// Sets the space around the content.
    #[must_use]
    pub fn content_padding(mut self, padding: PaddingValues) -> Self {
        self.content_padding = padding;
        self
    }
}

/// Where a lazy grid is scrolled to, in items — Compose's `LazyGridState`.
#[derive(Clone)]
pub struct LazyGridState {
    list: LazyListState,
    lines: Rc<RefCell<GridLines>>,
}

impl PartialEq for LazyGridState {
    fn eq(&self, other: &Self) -> bool {
        self.list == other.list && Rc::ptr_eq(&self.lines, &other.lines)
    }
}

/// A [`LazyGridState`] that starts at the top.
#[composable]
pub fn rememberLazyGridState() -> LazyGridState {
    let list = rememberLazyListStateWithPosition(0, 0.0);
    let lines =
        cranpose_core::remember(|| Rc::new(RefCell::new(GridLines::default()))).with(Rc::clone);
    LazyGridState { list, lines }
}

impl Default for LazyGridState {
    fn default() -> Self {
        Self::new()
    }
}

impl LazyGridState {
    /// The first item of the first line that ends past the edge of the start
    /// content padding. A composable that reads it recomposes when it
    /// changes.
    pub fn first_visible_item_index(&self) -> usize {
        let line = self.list.first_visible_item_index();
        self.lines.borrow().line(line).first
    }

    /// How far the first visible line is scrolled past the start padding's
    /// edge.
    pub fn first_visible_item_scroll_offset(&self) -> f32 {
        self.list.first_visible_item_scroll_offset()
    }

    /// Scrolls the line of `index` to the edge of the start content padding,
    /// moved `offset` further.
    /// Before the grid's first layout it goes there on that layout.
    pub fn scroll_to_item(&self, index: usize, offset: f32) {
        let lines = self.lines.borrow();
        if lines.content.strong_count() == 0 {
            lines.pending.set(Some((index, offset)));
            return;
        }
        self.list.scroll_to_item(lines.line_of(index), offset);
    }

    /// The first item of the first visible line and how far that line is
    /// scrolled, or `None` once the slot that held this state was released.
    pub fn try_position(&self) -> Option<(usize, f32)> {
        let (line, offset) = self.list.try_position()?;
        Some((self.lines.borrow().line(line).first, offset))
    }

    /// A grid's state at its top, for code that remembers the state itself.
    /// Call it inside a `remember`, as [`LazyListState::new`].
    pub fn new() -> Self {
        Self {
            list: LazyListState::new(0, 0.0),
            lines: Rc::new(RefCell::new(GridLines::default())),
        }
    }

    /// [`Self::scroll_to_item`] with a spring, which a press on the grid
    /// stops.
    pub fn animate_scroll_to_item(&self, index: usize, offset: f32) {
        let line = self.lines.borrow().line_of(index);
        crate::AnimateScroll::animate_scroll_to_item(&self.list, line, offset);
    }

    /// Whether a drag, a fling or an animation moves the grid now:
    /// Compose's `isScrollInProgress`.
    pub fn is_scroll_in_progress(&self) -> bool {
        self.list.is_scroll_in_progress()
    }

    /// The state of the column the lines sit in, for a scroll indicator.
    pub fn lazy_list_state(&self) -> LazyListState {
        self.list
    }

    fn plan(&self, cells: GridCells, spacing: f32) -> LazyViewportPlan {
        LazyViewportPlan {
            grid: Some(CellLayout::Grid(GridLayout {
                cells,
                spacing,
                lines: Rc::clone(&self.lines),
            })),
            measure_viewport: measure_grid_viewport_entry,
            wrap_scroll_modifier: Some(grid_semantics),
        }
    }
}

/// What a lazy column or row lays its items out as, beside a list.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum CellLayout {
    /// Lines of cells.
    Grid(GridLayout),
    /// Lanes that items of their own lengths fill.
    Staggered(super::staggered::StaggeredLayout),
}

impl CellLayout {
    // How many lines there are, and how many cells or lanes lie across them.
    fn counts(&self) -> (Option<usize>, Option<usize>) {
        match self {
            Self::Grid(grid) => {
                let lines = grid.lines.borrow();
                (Some(lines.line_count), Some(lines.columns))
            }
            Self::Staggered(staggered) => (None, staggered.lane_count()),
        }
    }
}

/// What a grid measures with beside a list's configuration.
#[derive(Clone, Debug)]
pub(super) struct GridLayout {
    cells: GridCells,
    spacing: f32,
    /// The latest lines, which the grid's state maps its items with.
    lines: Rc<RefCell<GridLines>>,
}

impl PartialEq for GridLayout {
    fn eq(&self, other: &Self) -> bool {
        self.cells == other.cells
            && self.spacing == other.spacing
            && Rc::ptr_eq(&self.lines, &other.lines)
    }
}

/// A run of lines.
#[derive(Clone, Copy, Debug)]
struct Run {
    first_line: usize,
    lines: usize,
    first_item: usize,
    items: usize,
    kind: RunKind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum RunKind {
    /// Whole lines of one-cell items.
    Cells,
    /// A sticky header's line.
    Header,
    /// Lines whose first items are listed from `GridLines::starts[from]`:
    /// the lines with spans, and a line a run of one-cell items leaves part
    /// full.
    Listed { from: usize },
}

/// The items of one line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Line {
    first: usize,
    count: usize,
    header: bool,
}

/// An item of a line, the column it starts in and the columns it takes.
#[derive(Clone, Copy, Debug)]
struct Cell {
    item: usize,
    column: usize,
    span: usize,
}

/// How the items of a grid fall into lines. They are built once for a
/// content and a column count, and kept while the grid scrolls.
#[derive(Debug)]
pub(super) struct GridLines {
    columns: usize,
    runs: Vec<Run>,
    /// The first item of each line of the listed runs.
    starts: Vec<usize>,
    /// The lines of the sticky headers.
    headers: Vec<usize>,
    line_count: usize,
    /// The content the lines were built from. A weak pointer keeps its
    /// address from being reused by a later content.
    content: Weak<LazyListIntervalContent>,
    /// An item to scroll to that came before the lines were built, as a
    /// restored position does; the next measure moves to its line.
    pending: std::cell::Cell<Option<(usize, f32)>>,
}

impl Default for GridLines {
    fn default() -> Self {
        Self {
            columns: 1,
            runs: Vec::new(),
            starts: Vec::new(),
            headers: Vec::new(),
            line_count: 0,
            content: Weak::new(),
            pending: std::cell::Cell::new(None),
        }
    }
}

impl GridLines {
    fn new(content: &Rc<LazyListIntervalContent>, columns: usize) -> Self {
        let mut lines = Self {
            columns,
            content: Rc::downgrade(content),
            ..Self::default()
        };
        let mut builder = LineBuilder {
            lines: &mut lines,
            used: 0,
        };
        let mut headers = content.header_indices().iter().peekable();
        for interval in content.intervals() {
            if headers.next_if_eq(&&interval.start_index).is_some() {
                builder.header(interval.start_index);
            } else if let Some(span) = &interval.span {
                for local in 0..interval.count {
                    builder.spanned(interval.start_index + local, |left| {
                        span(line_span_scope(columns, left), local)
                    });
                }
            } else {
                builder.cells(interval.start_index, interval.count);
            }
        }
        lines
    }

    /// Whether these are the lines of `content` in `columns`.
    fn built_for(&self, content: &Rc<LazyListIntervalContent>, columns: usize) -> bool {
        self.columns == columns && std::ptr::eq(self.content.as_ptr(), Rc::as_ptr(content))
    }

    fn push_run(&mut self, kind: RunKind, first_item: usize, items: usize, lines: usize) {
        self.runs.push(Run {
            first_line: self.line_count,
            lines,
            first_item,
            items,
            kind,
        });
        self.line_count += lines;
    }

    /// The items of `line`; past the end, an empty line.
    fn line(&self, line: usize) -> Line {
        let at = self.runs.partition_point(|run| run.first_line <= line);
        let Some(run) = at
            .checked_sub(1)
            .and_then(|at| self.runs.get(at))
            .filter(|run| line < run.first_line + run.lines)
        else {
            return Line {
                first: self.runs.last().map_or(0, |run| run.first_item + run.items),
                count: 0,
                header: false,
            };
        };
        let in_run = line - run.first_line;
        match run.kind {
            RunKind::Header => Line {
                first: run.first_item,
                count: 1,
                header: true,
            },
            RunKind::Cells => Line {
                first: run.first_item + in_run * self.columns,
                count: self.columns,
                header: false,
            },
            RunKind::Listed { from } => {
                let first = self.starts[from + in_run];
                let end = if in_run + 1 < run.lines {
                    self.starts[from + in_run + 1]
                } else {
                    run.first_item + run.items
                };
                Line {
                    first,
                    count: end - first,
                    header: false,
                }
            }
        }
    }

    /// The line `item` sits in.
    fn line_of(&self, item: usize) -> usize {
        let at = self.runs.partition_point(|run| run.first_item <= item);
        at.checked_sub(1)
            .and_then(|at| self.runs.get(at))
            .map_or(item, |run| match run.kind {
                RunKind::Header => run.first_line,
                RunKind::Cells => run.first_line + (item - run.first_item) / self.columns,
                RunKind::Listed { from } => {
                    let starts = &self.starts[from..from + run.lines];
                    run.first_line
                        + starts
                            .partition_point(|&start| start <= item)
                            .saturating_sub(1)
                }
            })
    }

    /// The cells of `line`, whose spans `content` gives.
    fn cells<'c>(
        &self,
        line: Line,
        content: &'c LazyListIntervalContent,
    ) -> impl Iterator<Item = Cell> + use<'c> {
        let columns = self.columns;
        let mut column = 0;
        (line.first..line.first + line.count).map(move |item| {
            let left = columns.saturating_sub(column).max(1);
            let span = if line.header {
                columns
            } else {
                content
                    .with_interval(item, |local, interval| {
                        interval
                            .span
                            .as_ref()
                            .map(|span| span(line_span_scope(columns, left), local))
                    })
                    .flatten()
                    .map_or(1, |span| span.clamp(1, left))
            };
            let cell = Cell { item, column, span };
            column += span;
            cell
        })
    }
}

pub(super) fn line_span_scope(columns: usize, left: usize) -> LazyGridItemSpanScope {
    LazyGridItemSpanScope {
        max_line_span: columns,
        max_current_line_span: left,
    }
}

/// Fills the lines of a grid item by item, as Compose's grid does: an item
/// that takes more cells than its line has left starts the next line.
struct LineBuilder<'l> {
    lines: &'l mut GridLines,
    /// The cells taken in the open line; none when no line is open.
    used: usize,
}

impl LineBuilder<'_> {
    fn header(&mut self, item: usize) {
        self.used = 0;
        let lines = &mut *self.lines;
        lines.headers.push(lines.line_count);
        lines.push_run(RunKind::Header, item, 1, 1);
    }

    fn cells(&mut self, mut first: usize, mut count: usize) {
        let columns = self.lines.columns;
        if self.used > 0 {
            let joined = count.min(columns - self.used);
            self.join(joined, joined);
            first += joined;
            count -= joined;
        }
        let whole = count / columns;
        if whole > 0 {
            self.lines
                .push_run(RunKind::Cells, first, whole * columns, whole);
            first += whole * columns;
            count -= whole * columns;
        }
        if count > 0 {
            self.open(first);
            self.join(count, count);
        }
    }

    /// Adds `item`, whose span `span_of` gives from the cells left in its
    /// line.
    fn spanned(&mut self, item: usize, span_of: impl Fn(usize) -> usize) {
        let columns = self.lines.columns;
        let mut span = span_of(columns - self.used).clamp(1, columns);
        if span > columns - self.used {
            self.used = 0;
            span = span_of(columns).clamp(1, columns);
        }
        if self.used == 0 {
            self.open(item);
        }
        self.join(1, span);
    }

    /// Starts a listed line at `item`.
    fn open(&mut self, item: usize) {
        let lines = &mut *self.lines;
        let listed = lines
            .runs
            .last()
            .is_some_and(|run| matches!(run.kind, RunKind::Listed { .. }));
        if !listed {
            let from = lines.starts.len();
            lines.push_run(RunKind::Listed { from }, item, 0, 0);
        }
        lines.starts.push(item);
        lines.line_count += 1;
        if let Some(run) = lines.runs.last_mut() {
            run.lines += 1;
        }
    }

    /// Adds `items` that take `cells` to the open line.
    fn join(&mut self, items: usize, cells: usize) {
        if let Some(run) = self.lines.runs.last_mut() {
            run.items += items;
        }
        self.used += cells;
        if self.used == self.lines.columns {
            self.used = 0;
        }
    }
}
/// The widths of a line's cells in whole device pixels, as Compose's grid
/// gives them: the pixels left over go one each to the first columns.
#[derive(Clone, Copy, Debug)]
pub(super) struct CellSizes {
    /// The device pixels of the narrower columns.
    base: f32,
    /// How many columns, from the first, are one device pixel wider.
    wide: usize,
    /// The device pixels between two columns.
    spacing: f32,
    density: f32,
}

impl CellSizes {
    pub(super) fn new(available: f32, columns: usize, spacing: f32, density: f32) -> Self {
        let density = density.max(f32::EPSILON);
        let spacing = whole::floor(spacing.max(0.0) * density + 0.5);
        // `available` is a device-pixel count divided by `density`, which at
        // fractional densities can scale back a hair below the integer count;
        // round to the nearest pixel rather than flooring away a whole pixel.
        let available = whole::floor(available.max(0.0) * density + 0.5);
        let cells = (available - spacing * (columns - 1) as f32).max(0.0);
        let base = (cells / columns as f32).floor();
        Self {
            base,
            wide: (cells - base * columns as f32) as usize,
            spacing,
            density,
        }
    }

    /// The sizes with every column `size` logical pixels wide, when they
    /// would be wider: the width left over stays empty at the end.
    fn at_most(self, size: f32) -> Self {
        let size = whole::floor(size.max(0.0) * self.density + 0.5);
        if size >= self.base {
            return self;
        }
        Self {
            base: size,
            wide: 0,
            ..self
        }
    }

    /// Where `column` starts, in logical pixels.
    pub(super) fn offset(&self, column: usize) -> f32 {
        (column as f32 * (self.base + self.spacing) + column.min(self.wide) as f32) / self.density
    }

    /// The width of a cell that takes `span` columns from `column`, with
    /// the spacing between them, in logical pixels.
    pub(super) fn width(&self, column: usize, span: usize) -> f32 {
        let wide = (column + span).min(self.wide) - column.min(self.wide);
        (span as f32 * self.base + (span - 1) as f32 * self.spacing + wide as f32) / self.density
    }
}

/// The lines of a grid as a measure pass's items: each line measures its
/// cells as list items, each at its cell's width, and its header at the
/// full width.
struct LazyGridLines<'s, 'a, 'i> {
    items: LazyListItems<'s, 'a, 'i>,
    lines: &'i GridLines,
    sizes: CellSizes,
    /// The width of a header's line.
    full: f32,
}

impl LazyGridLines<'_, '_, '_> {
    /// Measures `item` at `width`.
    fn measure_at(&mut self, width: f32, item: usize) -> LazyListMeasuredItem {
        self.items.inputs.cross_axis_size = width;
        self.items.item(item)
    }

    fn cell_width(&self, line: Line, cell: Cell) -> f32 {
        if line.header {
            self.full
        } else {
            self.sizes.width(cell.column, cell.span)
        }
    }

    // Composes and measures the line at `index`.
    fn line(&mut self, index: usize) -> LazyListMeasuredItem {
        let (lines, content) = (self.lines, self.items.inputs.content);
        let line = lines.line(index);
        if line.header {
            let mut header = self.measure_at(self.full, line.first);
            header.index = index;
            return header;
        }
        let mut roots = LazyItemRoots::default();
        let mut measurements = RootMeasurements::new();
        let mut measured_cells = true;
        let mut child_cross_offsets = SmallOffsetVec::new();
        let mut child_main_sizes = SmallOffsetVec::new();
        let (mut main_axis_size, mut cross_axis_size) = (0.0_f32, 0.0);
        for cell in lines.cells(line, content) {
            let cross = self.sizes.offset(cell.column);
            let item = self.measure_at(self.cell_width(line, cell), cell.item);
            main_axis_size = main_axis_size.max(item.main_axis_size);
            cross_axis_size = cross + item.cross_axis_size;
            let cell_roots = &item.roots;
            match root_measurements(cell_roots) {
                Some(cell_measurements) => measurements.extend(cell_measurements.iter().copied()),
                None => measured_cells = false,
            }
            for (root, &node_id) in cell_roots.node_ids.iter().enumerate() {
                let start = cell_roots.child_offsets.get(root).copied().unwrap_or(0.0);
                let end = cell_roots
                    .child_offsets
                    .get(root + 1)
                    .copied()
                    .unwrap_or(item.main_axis_size);
                roots.node_ids.push(node_id);
                roots.child_offsets.push(start);
                roots.child_cross_axis_sizes.push(
                    cell_roots
                        .child_cross_axis_sizes
                        .get(root)
                        .copied()
                        .unwrap_or(item.cross_axis_size),
                );
                child_cross_offsets.push(cross);
                child_main_sizes.push(end - start);
            }
        }
        // A line has a measurement for each root or none.
        roots.measurements = measured_cells.then(|| Rc::new(measurements) as Rc<dyn Any>);
        let mut measured = LazyListMeasuredItem::new(
            index,
            content.get_key(line.first).to_slot_id(),
            None,
            main_axis_size.max(1.0),
            cross_axis_size,
            Rc::new(roots),
        );
        measured.child_cross_offsets = child_cross_offsets;
        measured.child_main_sizes = child_main_sizes;
        measured
    }
}

impl LazyItemSource for LazyGridLines<'_, '_, '_> {
    type Refusal = Infallible;

    fn measure(&mut self, index: usize) -> Result<LazyListMeasuredItem, Infallible> {
        Ok(self.line(index))
    }

    fn key(&self, index: usize) -> u64 {
        let first = self.lines.line(index).first;
        self.items.inputs.content.get_key(first).to_slot_id()
    }

    fn keep_beyond(&mut self, index: usize, distance: f32) -> Result<BeyondItem, Infallible> {
        let (lines, content) = (self.lines, self.items.inputs.content);
        let line = lines.line(index);
        let place = self.items.place_beyond;
        for cell in lines.cells(line, content) {
            let composed = self.items.composed(cell.item);
            if !self.items.admits(composed, distance) {
                return Ok(BeyondItem::Declined);
            }
            if !place {
                self.items.inputs.cross_axis_size = self.cell_width(line, cell);
                self.items.keep(cell.item, composed);
            }
        }
        Ok(if place {
            BeyondItem::Placed(self.line(index))
        } else {
            BeyondItem::Kept
        })
    }

    fn item_list(&mut self) -> Vec<LazyListMeasuredItem> {
        self.items
            .inputs
            .measured_item_cache
            .borrow_mut()
            .take_item_list()
    }
}

/// Measures the lines of a grid's viewport and holds its sticky header, and
/// returns them with the number of lines.
fn measure_grid_viewport_entry(
    scope: &mut SubcomposeMeasureScopeImpl<'_>,
    content: &Rc<LazyListIntervalContent>,
    context: &LazyListMeasureContext<'_>,
    frame: &LazyFrame,
) -> (LazyListMeasureResult, usize) {
    let Some(CellLayout::Grid(grid)) = &context.config.grid else {
        unreachable!("grid plan always carries a GridLayout");
    };
    measure_grid_viewport(scope, content, context, frame, grid)
}

fn measure_grid_viewport(
    scope: &mut SubcomposeMeasureScopeImpl<'_>,
    content: &Rc<LazyListIntervalContent>,
    context: &LazyListMeasureContext<'_>,
    frame: &LazyFrame,
    grid: &GridLayout,
) -> (LazyListMeasureResult, usize) {
    let state = context.state;
    let available = frame.item_cross_axis_size;
    let density = scope.density();
    let columns = grid.cells.columns(available, grid.spacing, density);
    if !grid.lines.borrow().built_for(content, columns) {
        let pending = grid.lines.borrow().pending.take();
        *grid.lines.borrow_mut() = GridLines::new(content, columns);
        grid.lines.borrow().pending.set(pending);
    }
    // A cell composed in this pass may read the grid's state, which reads
    // the lines.
    let lines = grid.lines.borrow();
    if let Some((item, offset)) = lines.pending.take() {
        state.scroll_to_item(lines.line_of(item), offset);
    }
    let sizes = grid
        .cells
        .sizes(available, columns, grid.spacing, scope.density());
    let line_count = lines.line_count;
    context
        .measured_item_cache
        .borrow_mut()
        .begin_pass(frame.axis, available, &|slot| scope.slot_is_retained(slot));
    let near_lines = state.nearest_range();
    let last = lines.line(near_lines.end.saturating_sub(1));
    let near = lines.line(near_lines.start).first..last.first + last.count;
    if line_count > 0 {
        let first = lines
            .line(state.first_visible_item_index_non_reactive())
            .first;
        state.update_scroll_position_if_item_moved(line_count, |slot_id| {
            content
                .index_by_last_known(slot_id, first, near.clone())
                .map(|item| lines.line_of(item))
        });
    }
    let first_item = std::cell::Cell::new(None);
    let inputs =
        LazyListItemMeasureInputs::new(context, (frame.axis, available), content, &first_item);
    // While the grid holds the focus, the focused cell's line stays placed
    // and so do the lines beyond the viewport, where a focus search can move
    // into them.
    let focused = focused_lazy_item(scope, &inputs).map(|item| lines.line_of(item));
    let node_id = scope.root_id();
    let scroll_delta = state.peek_scroll_delta();
    let mut source = LazyGridLines {
        items: LazyListItems {
            scope: &mut *scope,
            inputs,
            near,
            scroll_delta,
            skipped_slots_recycled: false,
            place_beyond: focused.is_some(),
            beyond: None,
        },
        lines: &lines,
        sizes,
        full: available,
    };
    source.items.beyond =
        beyond_composition(state, source.items.scroll_delta, source.items.place_beyond);
    let mut result = measure_lazy_list_with_beyond_bounds_policy(
        line_count,
        state,
        frame.raw_viewport_size,
        available,
        &context.config.measure,
        &mut source,
    );
    request_beyond_items(source.items.beyond, node_id);
    if let Some(line) = focused {
        // Measured after the pass, which recycles the slots a forward scroll
        // skips from its first measured line.
        let line = source.line(line);
        place_focused_lazy_item(
            &mut result,
            line,
            std::iter::empty(),
            context.config.measure.spacing,
        );
    }
    if !lines.headers.is_empty() {
        pin_sticky_header(&mut result, &lines.headers, |line| source.line(line));
    }
    (result, line_count)
}

// Tells a screen reader a grid's lines and the cells across them, where a
// list's scroll semantics report one column.
pub(super) fn grid_semantics(
    modifier: Modifier,
    grid: Option<&CellLayout>,
    axis: Axis,
) -> Modifier {
    let Some(cells) = grid.cloned() else {
        return modifier;
    };
    modifier.semantics(move |config| {
        let (lines, across) = cells.counts();
        let (rows, columns) = if axis.is_vertical() {
            (lines, across)
        } else {
            (across, lines)
        };
        config.collection = Some(cranpose_foundation::CollectionInfo { rows, columns });
    })
}

/// Composes and measures the items needed for a vertical grid's viewport,
/// in lines of cells — Compose's `LazyVerticalGrid`. `content` adds the
/// items as a [`LazyColumn`](super::LazyColumn)'s does, and
/// [`LazyItems::span`](cranpose_foundation::lazy::LazyItems::span) gives an
/// item more columns of its line. A sticky header takes a whole line and
/// holds the top while the lines under it scroll.
pub fn LazyVerticalGrid<F>(
    modifier: Modifier,
    state: LazyGridState,
    spec: LazyVerticalGridSpec,
    content: F,
) -> NodeId
where
    F: FnOnce(&mut LazyListIntervalContent),
{
    let column = LazyColumnSpec {
        vertical_arrangement: spec.vertical_arrangement,
        content_padding: spec.content_padding,
        beyond_bounds_item_count: spec.beyond_bounds_item_count,
        reverse_layout: spec.reverse_layout,
    };
    let plan = state.plan(spec.columns, spec.horizontal_spacing);
    LazyColumnNode(
        modifier,
        state.list,
        column,
        plan,
        LazyListContentHandle::build(content),
    )
}

/// Composes and measures the items needed for a horizontal grid's
/// viewport, in columns of cells from top to bottom — Compose's
/// `LazyHorizontalGrid`. A span gives an item more rows of its column, and
/// a sticky header takes a whole column and holds the start edge.
pub fn LazyHorizontalGrid<F>(
    modifier: Modifier,
    state: LazyGridState,
    spec: LazyHorizontalGridSpec,
    content: F,
) -> NodeId
where
    F: FnOnce(&mut LazyListIntervalContent),
{
    let row = LazyRowSpec {
        horizontal_arrangement: spec.horizontal_arrangement,
        content_padding: spec.content_padding,
        beyond_bounds_item_count: spec.beyond_bounds_item_count,
        reverse_layout: spec.reverse_layout,
    };
    let plan = state.plan(spec.rows, spec.vertical_spacing);
    LazyRowNode(
        modifier,
        state.list,
        row,
        plan,
        LazyListContentHandle::build(content),
    )
}
