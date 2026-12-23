// `derivedStateOf` away from a composable's body: in a `remember`, as Compose
// writes it, and outside a composition.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{
    Composition, MemoryApplier, MutableState, State, derivedStateOf, location_key, mutableStateOf,
    remember,
};

/// The value a composable that remembers a derived state showed in each of
/// its compositions.
type Shown = Rc<RefCell<Vec<bool>>>;

struct Counter {
    count: MutableState<u32>,
    big: State<bool>,
}

fn composition() -> Composition<MemoryApplier> {
    Composition::new(MemoryApplier::new())
}

fn recompose(composition: &mut Composition<MemoryApplier>) {
    composition
        .process_invalid_scopes()
        .expect("recomposition succeeds");
}

/// Renders a composable whose body is `body`, spelled out the way
/// `#[composable]` expands it.
fn render(composition: &mut Composition<MemoryApplier>, body: impl Fn() + 'static) {
    let body: Rc<dyn Fn()> = Rc::new(body);
    composition
        .render(location_key(file!(), line!(), column!()), move || {
            cranpose_core::with_current_composer(|composer| {
                composer.with_group(location_key(file!(), line!(), column!()), |composer| {
                    let again = Rc::clone(&body);
                    composer.set_recompose_callback(move |_| again());
                    body();
                });
            });
        })
        .expect("render succeeds");
}

#[test]
fn a_remembered_derived_state_recomposes_its_reader_only_for_a_new_value() {
    let mut composition = composition();
    let source = mutableStateOf(2u32);
    let shown = Shown::default();
    let seen = Rc::clone(&shown);
    render(&mut composition, move || {
        let big = remember(|| derivedStateOf(move || source.get() >= 10)).with(|big| *big);
        seen.borrow_mut().push(big.get());
    });
    assert_eq!(*shown.borrow(), [false]);

    source.set(3);
    recompose(&mut composition);
    assert_eq!(*shown.borrow(), [false], "the derived value stayed");

    source.set(12);
    recompose(&mut composition);
    assert_eq!(*shown.borrow(), [false, true]);
}

#[test]
fn a_holder_remembered_whole_keeps_its_derived_state() {
    let mut composition = composition();
    let holder: Rc<RefCell<Option<Rc<Counter>>>> = Rc::default();
    let shown = Shown::default();
    let (kept, seen) = (Rc::clone(&holder), Rc::clone(&shown));
    render(&mut composition, move || {
        let counter = remember(|| {
            let count = mutableStateOf(0u32);
            Rc::new(Counter {
                count,
                big: derivedStateOf(move || count.get() >= 10),
            })
        })
        .with(Rc::clone);
        seen.borrow_mut().push(counter.big.get());
        *kept.borrow_mut() = Some(counter);
    });
    let counter = holder.borrow().clone().expect("the body kept its holder");

    counter.count.set(10);
    assert!(
        counter.big.get(),
        "a read after a write and before the recomposition sees the new value"
    );
    recompose(&mut composition);
    assert_eq!(*shown.borrow(), [false, true]);
}

#[test]
fn a_derived_state_leaves_with_the_remember_that_built_it() {
    let mut composition = composition();
    let source = mutableStateOf(1u32);
    let here = mutableStateOf(true);
    let runs = Rc::new(Cell::new(0u32));
    let counted = Rc::clone(&runs);
    render(&mut composition, move || {
        if here.get() {
            let counted = Rc::clone(&counted);
            remember(move || {
                // A state only the calculation holds: it leaves with it.
                let own = cranpose_core::ownedMutableStateOf(1u32);
                derivedStateOf(move || {
                    counted.set(counted.get() + 1);
                    source.get() + own.get()
                })
            })
            .with(State::get);
        }
    });
    assert_eq!(runs.get(), 1);
    let (cells, free) = composition.runtime_handle().state_arena_stats();

    here.set(false);
    recompose(&mut composition);
    source.set(2);
    recompose(&mut composition);
    assert_eq!(runs.get(), 1, "a released derived state derives nothing");
    assert_eq!(
        composition.runtime_handle().state_arena_stats(),
        (cells, free + 2),
        "the derived state and the state its calculation held are free"
    );
}

#[test]
fn a_derived_state_made_outside_a_composition_follows_another_one() {
    let mut composition = composition();
    let source = mutableStateOf(3u32);
    let runs = Rc::new(Cell::new(0u32));
    let counted = Rc::clone(&runs);
    let tens = derivedStateOf(move || source.get() / 10);
    let label = derivedStateOf(move || {
        counted.set(counted.get() + 1);
        format!("{}", tens.get())
    });
    assert_eq!(label.get(), "0");

    source.set(25);
    recompose(&mut composition);
    assert_eq!(label.get(), "2");
    assert_eq!(runs.get(), 2);

    source.set(26);
    recompose(&mut composition);
    assert_eq!(label.get(), "2");
    assert_eq!(runs.get(), 2, "the state it reads kept its value");
}
