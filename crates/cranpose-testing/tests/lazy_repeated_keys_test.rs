// A lazy list that names two of its rows with one key shows both, each in its
// place, and scrolls past them. An app that groups its rows by a date or a name
// repeats a key when a group comes twice.

use std::{cell::Cell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, mutableStateOf, remember};
use cranpose_foundation::lazy::LazyListState;
use cranpose_testing::{robot::TestRenderer, robot_assertions::find_semantics_node};
use cranpose_ui::{
    Column, ColumnSpec, GridCells, LazyColumn, LazyColumnSpec, LazyListScope, LazyVerticalGrid,
    LazyVerticalGridSpec, LazyVerticalStaggeredGrid, LazyVerticalStaggeredGridSpec, Modifier, Text,
    TextStyle, rememberLazyGridState, rememberLazyListState, rememberLazyStaggeredGridState,
    round_scaling_list::CentreAnchor,
    widgets::wear::{
        WearScalingLazyColumn, WearScalingLazyColumnSpec, rememberWearScalingListState,
    },
};

const ROW: f32 = 40.0;
const ROWS: u64 = 60;
const HEIGHT: f32 = 400.0;

// The key of the row at `index`: the row at 7 names itself as the row at 2.
fn key(index: u64) -> u64 {
    if index == 7 { 2 } else { index }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Column,
    Grid,
    StaggeredGrid,
}

const KINDS: [Kind; 3] = [Kind::Column, Kind::Grid, Kind::StaggeredGrid];

struct List {
    shell: AppShell<TestRenderer>,
    state: LazyListState,
    // The content reads it: a write composes the list again.
    revision: MutableState<u32>,
}

fn rows(scope: &mut impl LazyListScope) {
    for index in 0..ROWS {
        scope.item_keyed(Some(key(index)), None, move || row(index));
    }
}

fn compose(kind: Kind) -> LazyListState {
    let modifier = Modifier::empty().size_points(200.0, HEIGHT);
    match kind {
        Kind::Column => {
            let state = rememberLazyListState();
            LazyColumn(modifier, state, LazyColumnSpec::default(), |scope| {
                rows(scope);
            });
            state
        }
        Kind::Grid => {
            let state = rememberLazyGridState();
            let list = state.lazy_list_state();
            let spec = LazyVerticalGridSpec::new(GridCells::Fixed(1));
            LazyVerticalGrid(modifier, state, spec, rows);
            list
        }
        Kind::StaggeredGrid => {
            let state = rememberLazyStaggeredGridState();
            let list = state.lazy_list_state();
            let spec = LazyVerticalStaggeredGridSpec::new(GridCells::Fixed(1));
            LazyVerticalStaggeredGrid(modifier, state, spec, rows);
            list
        }
    }
}

fn shell(content: impl FnMut() + 'static) -> AppShell<TestRenderer> {
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        content,
    );
    shell.set_viewport(200.0, HEIGHT);
    shell.set_buffer_size(200, 400);
    shell.set_semantics_enabled(true);
    shell.update();
    shell
}

// The rows in the viewport and where each starts.
fn shown(shell: &mut AppShell<TestRenderer>) -> Vec<(u64, f32)> {
    let tree = shell.semantics_tree().expect("semantics");
    (0..ROWS)
        .filter_map(|index| {
            let name = format!("Row {index}");
            let node = find_semantics_node(tree.root(), &|node| {
                node.description.as_deref() == Some(name.as_str())
            })?;
            let top = node.bounds.y;
            (top > -ROW && top < HEIGHT).then_some((index, top))
        })
        .collect()
}

impl List {
    fn new(kind: Kind) -> Self {
        let captured = Rc::new(Cell::new(None));
        let handles = Rc::clone(&captured);
        let shell = shell(move || {
            let revision = remember(|| mutableStateOf(0_u32)).with(|revision| *revision);
            let _: u32 = revision.get();
            let state = compose(kind);
            handles.set(Some((state, revision)));
        });
        let (state, revision) = captured.take().expect("composed list");
        Self {
            shell,
            state,
            revision,
        }
    }

    fn scroll_by(&mut self, delta: f32) {
        self.state.dispatch_scroll_delta(delta);
        self.shell.update();
    }

    fn compose_again(&mut self) {
        self.revision.set(self.revision.get_non_reactive() + 1);
        self.shell.update();
    }

    fn assert_scrolled(&mut self, scrolled: f32, case: &str) {
        let expected: Vec<_> = (0..ROWS)
            .map(|index| (index, index as f32 * ROW - scrolled))
            .filter(|&(_, top)| top > -ROW && top < HEIGHT)
            .collect();
        assert_eq!(shown(&mut self.shell), expected, "{case} at {scrolled}");
    }
}

fn row(index: u64) {
    Column(
        Modifier::empty()
            .fill_max_width()
            .height(ROW)
            .clickable(|_| {})
            .content_description(format!("Row {index}")),
        ColumnSpec::default(),
        move || {
            Text(
                format!("Row {index}"),
                Modifier::empty(),
                TextStyle::default(),
            );
        },
    );
}

#[test]
fn a_list_scrolls_past_the_rows_of_a_repeated_key_and_back() {
    for kind in KINDS {
        let mut list = List::new(kind);
        let mut scrolled = 0.0;
        list.assert_scrolled(scrolled, &format!("{kind:?}"));
        for delta in [-28.0_f32, 28.0].into_iter().flat_map(|step| [step; 50]) {
            list.scroll_by(delta);
            scrolled -= delta;
            list.assert_scrolled(scrolled, &format!("{kind:?}"));
        }
    }
}

#[test]
fn a_list_composed_again_stays_at_the_row_of_a_repeated_key() {
    for kind in KINDS {
        for row in [2.0_f32, 7.0] {
            let mut list = List::new(kind);
            let scrolled = row * ROW + 5.0;
            list.scroll_by(-scrolled);
            list.assert_scrolled(scrolled, &format!("{kind:?}"));
            list.compose_again();
            list.assert_scrolled(scrolled, &format!("{kind:?} composed again"));
        }
    }
}

#[test]
fn a_watch_list_shows_both_rows_of_a_repeated_key() {
    let mut shell = shell(|| {
        let state = rememberWearScalingListState(CentreAnchor::default());
        WearScalingLazyColumn(
            Modifier::empty().size_points(200.0, HEIGHT),
            state,
            WearScalingLazyColumnSpec::default(),
            |scope| {
                for index in 0..4 {
                    scope.item_keyed(Some(index % 2), None, move || row(index));
                }
            },
        );
    });
    let shown: Vec<_> = shown(&mut shell).into_iter().map(|(row, _)| row).collect();
    assert_eq!(shown, [0, 1, 2, 3]);
}
