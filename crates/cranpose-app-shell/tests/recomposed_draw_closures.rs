// A recomposition makes the draw closures of its modifiers again. A closure
// literal that captured the same values as before leaves what its node drew.
// One that captured another value, or a value that cannot be compared, draws
// again. A draw that reads what a layout, a scroll or another draw left in a
// state follows that state, with no recomposition.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::AppShell;
use cranpose_core::{
    MutableState, State, current_runtime_handle, derivedStateOf, mutableStateOf, remember,
    run_in_mutable_snapshot,
};
use cranpose_foundation::{
    lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState},
    text::TextFieldState,
};
use cranpose_macros::composable;
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, HorizontalPager, LayerShape, LazyColumn,
    LazyColumnSpec, Modifier, PagerSpec, PagerState, Point, RoundedCornerShape, ScrollState,
    Shadow, ShadowScope, rememberPagerState, rememberScrollState,
    round_scaling_list::CentreAnchor,
    widgets::wear::{
        WearScalingLazyColumn, WearScalingLazyColumnSpec, WearScalingListState,
        rememberWearScalingListState,
    },
};
use cranpose_ui_graphics::{Brush, DrawScope};

mod support;
use support::{CheckingRenderer, checking_shell};

const SIDE: f32 = 4.0;

thread_local! {
    static DRAWN: RefCell<Vec<f32>> = const { RefCell::new(Vec::new()) };
}

// Draws `level` and notes that it did.
fn draw_level(scope: &mut dyn DrawScope, level: f32) {
    DRAWN.with_borrow_mut(|drawn| drawn.push(level));
    scope.draw_rect(Brush::solid(Color(level / 100.0, 0.0, 0.0, 1.0)));
}

fn note_shadow(shadow: &mut ShadowScope, level: f32) {
    DRAWN.with_borrow_mut(|drawn| drawn.push(level));
    shadow.radius = 2.0;
}

// The levels drawn since the last call. A scene update draws siblings in any
// order, so they come sorted.
fn drawn() -> Vec<f32> {
    let mut levels = DRAWN.take();
    levels.sort_unstable_by(f32::total_cmp);
    levels
}

// Expected levels, written in the order of the tiles, as `drawn` gives them.
fn sorted<const N: usize>(mut levels: [f32; N]) -> [f32; N] {
    levels.sort_unstable_by(f32::total_cmp);
    levels
}

#[derive(Clone, Copy, PartialEq)]
struct Handles {
    // Read by the composable alone.
    step: MutableState<usize>,
    level: MutableState<f32>,
}

fn shell_of(content: fn(Handles)) -> (AppShell<CheckingRenderer>, Handles) {
    let (shell, handles, ()) = shell_with(|| (), move |handles, ()| content(handles));
    (shell, handles)
}

// A shell whose content takes the state that `remembered` gives it.
fn shell_with<S: Copy + 'static>(
    remembered: fn() -> S,
    content: impl Fn(Handles, S) + 'static,
) -> (AppShell<CheckingRenderer>, Handles, S) {
    let handles = Rc::new(Cell::new(None));
    let given = Rc::clone(&handles);
    let (mut shell, _) = checking_shell(false, move || {
        let handles = remember(|| Handles {
            step: mutableStateOf(0),
            level: mutableStateOf(1.0),
        })
        .with(|handles| *handles);
        let state = remembered();
        given.set(Some((handles, state)));
        content(handles, state);
    });
    shell.update();
    let (handles, state) = handles.get().expect("the content composed");
    (shell, handles, state)
}

// Composes the content again with the same level.
fn recompose(shell: &mut AppShell<CheckingRenderer>, handles: Handles) {
    shell
        .app_context()
        .enter(|| handles.step.set(handles.step.get() + 1));
    shell.update();
}

fn set_level(shell: &mut AppShell<CheckingRenderer>, handles: Handles, level: f32) {
    shell.app_context().enter(|| handles.level.set(level));
    shell.update();
}

#[derive(Clone)]
struct Paint {
    level: f32,
    name: String,
}

const LEVEL: f32 = 5.0;

fn tile() -> Modifier {
    Modifier::empty().size_points(SIDE, SIDE)
}

#[composable]
fn Tile(modifier: Modifier) {
    Box(modifier, BoxSpec::default(), || {});
}

// Every closure here captures values that a recomposition leaves as they are.
#[composable]
fn ComparableCaptures(handles: Handles) {
    let step = handles.step.get();
    let level = handles.level.get();
    let tile: Modifier = tile();
    Tile(
        tile.clone()
            .draw_behind(move |scope| draw_level(scope, level)),
    );

    // The closure captures one field. Another field changes at each step.
    let paint = Paint {
        level: level + 1.0,
        name: format!("composed {step} times"),
    };
    let name = paint.name;
    assert!(name.starts_with("composed"), "the name left its struct");
    Tile(
        tile.clone()
            .draw_behind(move |scope| draw_level(scope, paint.level)),
    );

    // The closure binds its own `step`, in a pattern and in a closure.
    let pair = (level + 2.0, step);
    Tile(tile.clone().draw_with_content(move |scope| {
        scope.draw_content();
        let [step, ..] = [pair.0, 0.0];
        draw_level(scope, step);
    }));
    let next = level + 3.0;
    Tile(tile.clone().draw_behind(move |scope| {
        let mut levels = vec![(step_of(1), 0.0), (step_of(0), next)];
        levels.retain(|(step, _)| *step == 0);
        levels
            .iter()
            .for_each(|(step, level)| draw_level(scope, *step as f32 + *level));
    }));

    // A closure that does not move borrows a constant and a static text.
    let word: &'static str = if level > 10.0 { "eleven" } else { "one" };
    Tile(tile.draw_behind(|scope| draw_level(scope, LEVEL + word.len() as f32)));
}

fn step_of(step: usize) -> usize {
    step
}

#[test]
fn a_closure_over_the_same_values_draws_once() {
    let (mut shell, handles) = shell_of(|handles| ComparableCaptures(handles));
    assert_eq!(
        drawn(),
        sorted([1.0, 2.0, 3.0, 4.0, 8.0]),
        "the first frame draws each"
    );

    recompose(&mut shell, handles);
    // The third closure captures the pair's first field alone.
    assert_eq!(drawn(), [0.0; 0], "the captures are equal: nothing draws");

    set_level(&mut shell, handles, 11.0);
    assert_eq!(
        drawn(),
        sorted([11.0, 12.0, 13.0, 14.0, 11.0]),
        "each closure draws the value that it captured last"
    );
}

#[composable]
fn ShadowedNames(handles: Handles) {
    let level = handles.step.get() as f32;
    // The closure captures the inner `level`, which changes at each step.
    {
        let level = level + 20.0;
        let modifier: Modifier = tile();
        Tile(modifier.draw_behind(move |scope| draw_level(scope, level)));
    }
    // The closure inside binds `level`, and the one around it captures it.
    let modifier: Modifier = tile();
    Tile(modifier.draw_behind(move |scope| {
        let twice = |level: f32| level * 2.0;
        draw_level(scope, twice(level + 30.0));
    }));
    if let Some(level) = Some(level + 40.0) {
        let modifier: Modifier = tile();
        Tile(modifier.draw_behind(move |scope| draw_level(scope, level)));
    }
    match level + 50.0 {
        level if level < 0.0 => {}
        level => {
            let modifier: Modifier = tile();
            Tile(modifier.draw_behind(move |scope| draw_level(scope, level)));
        }
    }
}

#[test]
fn a_closure_draws_the_variable_that_its_scope_names() {
    let (mut shell, handles) = shell_of(|handles| ShadowedNames(handles));
    assert_eq!(drawn(), sorted([20.0, 60.0, 40.0, 50.0]));

    recompose(&mut shell, handles);
    assert_eq!(drawn(), sorted([21.0, 62.0, 41.0, 51.0]));
}

// Nothing says that `T` can be copied or compared.
#[composable]
fn Generic<T>(value: T, level: f32)
where
    T: Clone + PartialEq + Into<f32> + 'static,
{
    let modifier: Modifier = tile();
    Tile(modifier.draw_behind(move |scope| draw_level(scope, value.clone().into() + level)));
}

#[composable]
fn GenericOverStep(handles: Handles) {
    let step = handles.step.get();
    Generic(step as f32, 1.0);
}

#[test]
fn a_closure_over_a_generic_value_draws_again() {
    let (mut shell, handles) = shell_of(|handles| GenericOverStep(handles));
    assert_eq!(drawn(), [1.0]);

    recompose(&mut shell, handles);
    assert_eq!(drawn(), [2.0]);
}

#[composable]
fn ZeroOfEitherSign(handles: Handles) {
    let zero = if handles.step.get() == 0 {
        0.0
    } else {
        -0.0f32
    };
    let point = Point { x: zero, y: 1.0 };
    let modifier: Modifier = tile();
    Tile(modifier.draw_behind(move |scope| draw_level(scope, 1.0f32.copysign(zero))));
    let modifier: Modifier = tile();
    Tile(modifier.draw_behind(move |scope| draw_level(scope, sign_of(point))));
}

fn sign_of(point: Point) -> f32 {
    point.y.copysign(point.x)
}

#[test]
fn a_zero_of_the_other_sign_draws_again() {
    let (mut shell, handles) = shell_of(|handles| ZeroOfEitherSign(handles));
    assert_eq!(drawn(), sorted([1.0, 1.0]));

    recompose(&mut shell, handles);
    assert_eq!(drawn(), sorted([-1.0, -1.0]));

    recompose(&mut shell, handles);
    assert_eq!(drawn(), [0.0; 0], "the zero keeps its sign");
}

// A state that an app passes on in a struct of its own.
#[derive(Clone, Copy, PartialEq)]
struct Held<S> {
    state: S,
}

// Draws what `level` finds in `state`. It composes again at each step, with
// the same captures.
#[composable(no_skip)]
fn Reader<S>(handles: Handles, state: S, level: fn(Held<S>) -> f32)
where
    S: Copy + PartialEq + 'static,
{
    let _step = handles.step.get();
    let held = Held { state };
    let modifier: Modifier = tile();
    Tile(modifier.draw_behind(move |scope| draw_level(scope, level(held))));
}

// The rows of a content that grows at each step.
fn rows_of(handles: Handles) -> usize {
    4 * (1 + handles.step.get())
}

#[composable]
fn GrowingScroller(handles: Handles, scroll: ScrollState) {
    let height = 10.0 * rows_of(handles) as f32;
    Column(
        Modifier::empty()
            .size_points(SIDE, 10.0)
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        move || Tile(Modifier::empty().size_points(SIDE, height)),
    );
}

// The layout finds the extent of a scroller, and the draws that read it draw
// it in the same frame.
#[test]
fn a_draw_follows_the_extent_of_a_scroller() {
    let (mut shell, handles, scroll) = shell_with(
        || rememberScrollState!(0.0),
        |handles, scroll| {
            GrowingScroller(handles, scroll);
            Reader(handles, scroll, |held| held.state.max_value());
            Reader(handles, Some(scroll), |held| {
                held.state.map_or(0.0, |scroll| scroll.content_extent())
            });
            Reader(handles, scroll, |held| held.state.metrics().progress());
        },
    );
    assert_eq!(drawn(), sorted([30.0, 40.0, 0.0]));

    recompose(&mut shell, handles);
    assert_eq!(drawn(), sorted([70.0, 80.0, 0.0]));

    shell.app_context().enter(|| scroll.scroll_to(35.0));
    shell.update();
    assert_eq!(drawn(), [0.5], "only the progress moved");

    shell.update();
    assert_eq!(drawn(), [0.0; 0], "nothing changed");
}

// The level measures the list again at the same layout.
#[composable]
fn GrowingList(handles: Handles, list: LazyListState) {
    let rows = rows_of(handles);
    LazyColumn(
        Modifier::empty().size_points(SIDE + handles.level.get(), 20.0),
        list,
        LazyColumnSpec::default(),
        move |scope| {
            scope.items(LazyItems::new(rows), |_| {
                Tile(Modifier::empty().size_points(SIDE, 10.0));
            });
        },
    );
}

#[test]
fn a_draw_follows_the_layout_of_a_lazy_list() {
    let (mut shell, handles, list) = shell_with(rememberLazyListState, |handles, list| {
        GrowingList(handles, list);
        Reader(handles, list, |held| held.state.total_items_count() as f32);
        Reader(handles, list, |held| {
            held.state.first_visible_item_index() as f32
        });
        Reader(handles, list, |held| {
            f32::from(held.state.can_scroll_forward())
        });
        Reader(handles, list, |held| {
            let shown = held.state.with_layout_info(|info| {
                let last = info.visible_items_info.last();
                last.map_or(0, |item| item.index)
            });
            shown.map_or(0.0, |index| index as f32)
        });
    });
    assert_eq!(drawn(), sorted([4.0, 0.0, 1.0, 1.0]));

    recompose(&mut shell, handles);
    assert_eq!(drawn(), sorted([8.0, 1.0]), "the count changed");

    shell.app_context().enter(|| list.scroll_to_item(6, 0.0));
    shell.update();
    assert_eq!(drawn(), sorted([6.0, 0.0, 7.0]));

    set_level(&mut shell, handles, 3.0);
    assert_eq!(drawn(), [0.0; 0], "the measure left the same layout");
    shell.update();
    assert_eq!(drawn(), [0.0; 0]);
    assert!(!shell.needs_redraw(), "a list at rest asks for no frame");
}

// Reads the layout of the list that it composes, and measures the list again
// each time it runs.
#[composable]
fn ListWithItsViewport(handles: Handles, list: LazyListState) {
    let viewport = list.with_layout_info(|info| info.viewport_size);
    DRAWN.with_borrow_mut(|composed| composed.push(viewport.unwrap_or_default()));
    let height = 20.0 * handles.level.get();
    LazyColumn(
        Modifier::empty().size_points(SIDE, height),
        list,
        LazyColumnSpec::default(),
        |scope| {
            scope.items(LazyItems::new(4), |_| {
                Tile(Modifier::empty().size_points(SIDE, 10.0));
            });
        },
    );
}

// The measure of the list writes the state that this reads.
#[composable]
fn ForwardMark(list: LazyListState) {
    let forward = f32::from(list.can_scroll_forward());
    DRAWN.with_borrow_mut(|composed| composed.push(-forward));
}

#[test]
fn a_composable_hears_a_layout_once() {
    let (mut shell, handles, _) = shell_with(rememberLazyListState, |handles, list| {
        ListWithItsViewport(handles, list);
        ForwardMark(list);
    });
    shell.update();
    assert_eq!(
        drawn(),
        sorted([0.0, 0.0, 20.0, -1.0]),
        "the layout wrote both"
    );

    set_level(&mut shell, handles, 2.0);
    shell.update();
    assert_eq!(drawn(), sorted([20.0, 40.0, 0.0]), "all rows are visible");

    shell.update();
    assert_eq!(drawn(), [0.0; 0], "the same layout wakes no one");
    assert!(!shell.needs_redraw());
}

// What one draw of a scene leaves for the draws around it.
#[derive(Clone, Copy, PartialEq)]
struct LeftByDraw {
    written: MutableState<f32>,
    applied: MutableState<f32>,
    sum: State<f32>,
}

fn remember_left_by_draw() -> LeftByDraw {
    remember(|| {
        let written = mutableStateOf(0.0);
        let applied = mutableStateOf(0.0);
        LeftByDraw {
            written,
            applied,
            sum: derivedStateOf(move || written.get() + applied.get()),
        }
    })
    .with(|left| *left)
}

#[composable]
fn ReadersOfDraw(left: LeftByDraw) {
    Tile(tile().draw_behind(move |scope| draw_level(scope, left.written.get())));
    Tile(tile().draw_behind(move |scope| draw_level(scope, left.applied.get())));
    Tile(tile().draw_behind(move |scope| draw_level(scope, left.sum.get())));
    Tile(tile().graphics_layer_block(move |layer| {
        DRAWN.with_borrow_mut(|drawn| drawn.push(-left.sum.get()));
        layer.alpha = 0.5;
    }));
}

// The tile in the middle writes with `write` while it draws.
#[composable(no_skip)]
fn WriterAmongReaders(handles: Handles, left: LeftByDraw, write: fn(LeftByDraw, f32)) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        ReadersOfDraw(left);
        Tile(tile().draw_behind(move |scope| {
            let level = handles.level.get();
            write(left, level);
            draw_level(scope, 50.0 + level);
        }));
        ReadersOfDraw(left);
    });
}

fn write_here(left: LeftByDraw, level: f32) {
    left.written.set(level);
    run_in_mutable_snapshot(|| left.applied.set(10.0 * level))
        .expect("no other snapshot wrote the state");
}

fn write_from_a_thread(left: LeftByDraw, level: f32) {
    let runtime = current_runtime_handle().expect("the shell runs");
    let ui = runtime.dispatcher();
    std::thread::spawn(move || ui.post(move || write_here(left, level)))
        .join()
        .expect("the thread posts its writes");
}

// The first scene of a writer among readers, once they all followed it. The
// next change draws the writer alone, whose writes ask for a frame that draws
// each reader once.
fn first_scene(write: fn(LeftByDraw, f32)) -> Vec<f32> {
    let (mut shell, handles, _) = shell_with(remember_left_by_draw, move |handles, left| {
        WriterAmongReaders(handles, left, write);
    });
    // Around the writer the order counts: the readers before it draw first.
    let first = DRAWN.take();
    shell.update();
    drawn();

    set_level(&mut shell, handles, 2.0);
    assert_eq!(drawn(), [52.0], "the writer alone draws the change");
    assert!(shell.has_pending_ui(), "the writes ask for a frame");
    shell.update();
    assert_eq!(
        drawn(),
        sorted([2.0, 20.0, 22.0, -22.0, 2.0, 20.0, 22.0, -22.0]),
        "each reader draws the writes once"
    );

    shell.update();
    assert_eq!(drawn(), [0.0; 0], "nothing changed since");
    assert!(!shell.has_pending_ui(), "the scene rests");
    first
}

#[test]
fn a_draw_follows_what_another_draw_of_the_scene_writes() {
    let first = first_scene(write_here);
    assert_eq!(first[..4], [0.0; 4]);
    assert_eq!(first[4..9], [51.0, 1.0, 10.0, 11.0, -11.0]);
}

#[test]
fn a_scene_shows_one_value_of_a_state_that_a_thread_writes_meanwhile() {
    let first = first_scene(write_from_a_thread);
    assert_eq!(first[..9], [0.0, 0.0, 0.0, 0.0, 51.0, 0.0, 0.0, 0.0, 0.0]);
}

#[composable]
fn PagerOfGrowingPages(handles: Handles, pager: PagerState) {
    let width = 20.0 * (1 + handles.step.get()) as f32;
    HorizontalPager(
        Modifier::empty().size_points(width, SIDE),
        pager,
        PagerSpec::default(),
        5,
        |_| Tile(tile()),
    );
}

#[test]
fn a_draw_follows_the_pages_of_a_pager() {
    let (mut shell, handles, pager) = shell_with(
        || rememberPagerState(0),
        |handles, pager| {
            PagerOfGrowingPages(handles, pager);
            Reader(handles, pager, |held| held.state.current_page() as f32);
            Reader(handles, pager, |held| {
                held.state.current_page_offset_fraction()
            });
            Reader(handles, pager, |held| held.state.settled_page() as f32);
        },
    );
    assert_eq!(drawn(), sorted([0.0, 0.0, 0.0]));

    let list = pager.lazy_list_state();
    shell.app_context().enter(|| list.scroll_to_item(1, 5.0));
    shell.update();
    assert_eq!(drawn(), sorted([1.0, 0.25, 1.0]));

    recompose(&mut shell, handles);
    assert_eq!(
        drawn(),
        sorted([1.0, 0.125, 1.0]),
        "a page is twice as wide"
    );
}

#[test]
fn a_draw_follows_the_history_of_a_text_field() {
    let (mut shell, _, field) = shell_with(
        || remember(|| TextFieldState::new("ab")).with(|field| *field),
        |handles, field| {
            Reader(handles, field, |held| held.state.text_revision() as f32);
            Reader(handles, field, |held| {
                10.0 * f32::from(held.state.can_undo())
            });
            Reader(handles, field, |held| {
                100.0 * f32::from(held.state.can_redo())
            });
        },
    );
    assert_eq!(drawn(), sorted([0.0, 0.0, 0.0]));

    shell
        .app_context()
        .enter(|| field.edit(|buffer| buffer.insert("c")));
    shell.update();
    assert_eq!(
        drawn(),
        sorted([1.0, 10.0, 0.0]),
        "the first edit can be undone"
    );

    shell.app_context().enter(|| field.flush_undo_group());
    shell.update();
    assert_eq!(
        drawn(),
        [0.0; 0],
        "the end of a typing group changes nothing"
    );

    shell.app_context().enter(|| field.undo());
    shell.update();
    assert_eq!(drawn(), sorted([2.0, 0.0, 100.0]));
}

#[composable]
fn GrowingWearList(handles: Handles, list: WearScalingListState) {
    let rows = rows_of(handles);
    WearScalingLazyColumn(
        Modifier::empty().size_points(100.0, 100.0),
        list,
        WearScalingLazyColumnSpec::default(),
        move |scope| {
            scope.items(LazyItems::new(rows), |_| {
                Tile(Modifier::empty().size_points(100.0, 20.0));
            });
        },
    );
}

#[test]
fn a_draw_follows_the_layout_of_a_wear_list() {
    let (mut shell, handles, list) = shell_with(
        || rememberWearScalingListState(CentreAnchor::default()),
        |handles, list| {
            GrowingWearList(handles, list);
            Reader(handles, list, |held| {
                held.state.layout_info().item_count as f32
            });
            Reader(handles, list, |held| {
                10.0 * f32::from(held.state.contains_item(5))
            });
            Reader(handles, list, |held| {
                let first = held.state.visible_items().first().map(|item| item.index);
                100.0 * f32::from(first == Some(0))
            });
        },
    );
    assert_eq!(drawn(), sorted([4.0, 0.0, 100.0]));

    recompose(&mut shell, handles);
    assert_eq!(drawn(), sorted([8.0, 10.0, 100.0]));

    let far = CentreAnchor {
        index: 6,
        offset: 0.0,
    };
    shell.app_context().enter(|| list.set_anchor(far));
    shell.update();
    assert_eq!(drawn(), sorted([8.0, 10.0, 0.0]));

    shell.update();
    assert_eq!(drawn(), [0.0; 0], "nothing changed");
}

#[composable]
fn HiddenCaptures(handles: Handles, shared: Rc<Cell<f32>>) {
    let step = handles.step.get();
    let level = handles.level.get();
    let tile: Modifier = tile();
    // The closure cannot compare what the cell holds.
    Tile(
        tile.clone()
            .draw_behind(move |scope| draw_level(scope, shared.get())),
    );
    // A macro hides that the closure reads `step`.
    Tile(tile.clone().draw_behind(move |scope| {
        let text = format!("{step}");
        draw_level(scope, level + text.len() as f32);
    }));
    // A `String` is no `Copy` value.
    let label = format!("{step}");
    Tile(
        tile.clone()
            .draw_behind(move |scope| draw_level(scope, level + 1.0 + label.len() as f32)),
    );
    // The type of `parsed` follows from the closure.
    let parsed = "word".parse().unwrap();
    Tile(tile.draw_behind(move |scope| draw_level(scope, String::len(&parsed) as f32)));
}

#[test]
fn a_closure_that_cannot_be_compared_draws_again() {
    let shared = Rc::new(Cell::new(50.0));
    let given = Rc::clone(&shared);
    SHARED.set(Some(given));
    let (mut shell, handles) = shell_of(|handles| {
        let shared = SHARED.with_borrow(|shared| shared.clone().expect("the test set it"));
        HiddenCaptures(handles, shared);
    });
    assert_eq!(drawn(), sorted([50.0, 2.0, 3.0, 4.0]));

    shared.set(60.0);
    recompose(&mut shell, handles);
    assert_eq!(
        drawn(),
        sorted([60.0, 2.0, 3.0, 4.0]),
        "each closure draws again"
    );
}

thread_local! {
    static SHARED: RefCell<Option<Rc<Cell<f32>>>> = const { RefCell::new(None) };
}

// Its closures capture nothing, so no macro needs to name what they capture.
fn plain_tile() -> Modifier {
    Modifier::empty()
        .size_points(SIDE, SIDE)
        .draw_behind(|scope| draw_level(scope, 7.0))
        .drop_shadow(LayerShape::Rectangle, |shadow| note_shadow(shadow, 8.0))
}

#[composable]
fn PlainTile(handles: Handles) {
    let _: usize = handles.step.get();
    let shape = if handles.level.get() > 1.0 {
        LayerShape::Rounded(RoundedCornerShape::uniform(1.0))
    } else {
        LayerShape::Rectangle
    };
    Box(
        plain_tile().inner_shadow_value(shape, Shadow::default()),
        BoxSpec::default(),
        || {},
    );
}

#[test]
fn a_closure_that_captures_nothing_draws_once() {
    let (mut shell, handles) = shell_of(|handles| PlainTile(handles));
    assert_eq!(drawn(), sorted([7.0, 8.0]));

    recompose(&mut shell, handles);
    assert_eq!(drawn(), [0.0; 0], "the modifier is the same");
}
