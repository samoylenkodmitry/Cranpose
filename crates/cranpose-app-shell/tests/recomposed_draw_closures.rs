// A recomposition makes the draw closures of its modifiers again. A closure
// literal that captured the same values as before leaves what its node drew.
// One that captured another value, or a value that cannot be compared, draws
// again. A draw that reads what a layout or a scroll left in a state follows
// that state, with no recomposition.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, mutableStateOf, remember};
use cranpose_macros::composable;
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, LayerShape, Modifier, Point, RoundedCornerShape,
    ScrollState, Shadow, ShadowScope, rememberScrollState,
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

// The levels drawn since the last call.
fn drawn() -> Vec<f32> {
    DRAWN.take()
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
        [1.0, 2.0, 3.0, 4.0, 8.0],
        "the first frame draws each"
    );

    recompose(&mut shell, handles);
    // The third closure captures the pair's first field alone.
    assert_eq!(drawn(), [0.0; 0], "the captures are equal: nothing draws");

    set_level(&mut shell, handles, 11.0);
    assert_eq!(
        drawn(),
        [11.0, 12.0, 13.0, 14.0, 11.0],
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
    assert_eq!(drawn(), [20.0, 60.0, 40.0, 50.0]);

    recompose(&mut shell, handles);
    assert_eq!(drawn(), [21.0, 62.0, 41.0, 51.0]);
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
    assert_eq!(drawn(), [1.0, 1.0]);

    recompose(&mut shell, handles);
    assert_eq!(drawn(), [-1.0, -1.0]);

    recompose(&mut shell, handles);
    assert_eq!(drawn(), [0.0; 0], "the zero keeps its sign");
}

// A state that an app passes on in a struct of its own.
#[derive(Clone, Copy, PartialEq)]
struct Held<S> {
    state: S,
}

// The content grows at each step and composes again alone.
#[composable]
fn GrowingContent(handles: Handles, scroll: ScrollState) {
    let height = 40.0 * (1 + handles.step.get()) as f32;
    Column(
        Modifier::empty()
            .size_points(SIDE, 10.0)
            .vertical_scroll(scroll, false),
        ColumnSpec::default(),
        move || Tile(Modifier::empty().size_points(SIDE, height)),
    );
}

// Composes again at each step, with the same captures.
#[composable]
fn ScrollReaders(handles: Handles, scroll: ScrollState) {
    let _step = handles.step.get();
    let modifier: Modifier = tile();
    Tile(modifier.draw_behind(move |scope| draw_level(scope, scroll.max_value())));
    let held = Held { state: scroll };
    let modifier: Modifier = tile();
    Tile(modifier.draw_behind(move |scope| draw_level(scope, held.state.content_extent())));
    let perhaps = Some(scroll);
    let modifier: Modifier = tile();
    Tile(modifier.draw_behind(move |scope| {
        let travel = perhaps.map(|scroll| scroll.metrics());
        draw_level(scope, travel.map_or(0.0, |travel| travel.progress()));
    }));
}

// The layout finds the extent of a scroller, and the draws that read it draw
// it in the same frame.
#[test]
fn a_draw_follows_the_extent_of_a_scroller() {
    let (mut shell, handles, scroll) = shell_with(
        || rememberScrollState!(0.0),
        |handles, scroll| {
            GrowingContent(handles, scroll);
            ScrollReaders(handles, scroll);
        },
    );
    assert_eq!(drawn(), [30.0, 40.0, 0.0]);

    recompose(&mut shell, handles);
    assert_eq!(drawn(), [70.0, 80.0, 0.0]);

    shell.app_context().enter(|| scroll.scroll_to(35.0));
    shell.update();
    assert_eq!(drawn(), [0.5], "only the progress moved");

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
    assert_eq!(drawn(), [50.0, 2.0, 3.0, 4.0]);

    shared.set(60.0);
    recompose(&mut shell, handles);
    assert_eq!(drawn(), [60.0, 2.0, 3.0, 4.0], "each closure draws again");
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
    assert_eq!(drawn(), [7.0, 8.0]);

    recompose(&mut shell, handles);
    assert_eq!(drawn(), [0.0; 0], "the modifier is the same");
}
