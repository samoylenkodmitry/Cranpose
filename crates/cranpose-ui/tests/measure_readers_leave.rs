// A change of a state measures the layouts that read it in their measure, each
// once, while other readers of the same state leave and new ones come.

use std::{cell::RefCell, rc::Rc};

use cranpose_core::{MutableState, mutableStateOf, remember, with_key};
use cranpose_ui::{
    Column, ColumnSpec, LayoutModifierMeasureResult, Modifier, Size, Spacer, TestComposition,
    composable,
};

use crate::text_measured_layout_integration::layout_composition;

const VIEWPORT: Size = Size {
    width: 300.0,
    height: 400.0,
};

// The items measured since the last look.
type Measured = Rc<RefCell<Vec<u32>>>;

// What the measure of each item reads: whether it takes `shared`, and `shared`
// only then.
#[derive(Clone, Copy, PartialEq)]
struct Width {
    shared: MutableState<f32>,
    takes_shared: MutableState<bool>,
}

impl Width {
    fn get(self) -> f32 {
        if self.takes_shared.get() {
            self.shared.get()
        } else {
            5.0
        }
    }

    fn set(self, width: f32) {
        self.shared.set(width);
    }
}

#[composable]
fn Item(item: u32, width: Width, measured: Measured) {
    Spacer(Modifier::empty().layout(move |_, measurable, constraints| {
        measurable.measure(constraints);
        measured.borrow_mut().push(item);
        LayoutModifierMeasureResult::new(Size::new(width.get(), 10.0), 0.0, 0.0)
    }));
}

struct Page {
    composition: TestComposition,
    width: Width,
    items: MutableState<Vec<u32>>,
    measured: Measured,
}

impl Page {
    fn new(shown: &[u32]) -> Self {
        let measured = Measured::default();
        let states = Rc::new(RefCell::new(None));
        let composition = cranpose_ui::run_test_composition({
            let (measured, states) = (Rc::clone(&measured), Rc::clone(&states));
            let shown = shown.to_vec();
            move || {
                let (width, items) = remember(|| {
                    let width = Width {
                        shared: mutableStateOf(10.0),
                        takes_shared: mutableStateOf(true),
                    };
                    (width, mutableStateOf(shown.clone()))
                })
                .with(|held| (held.0, held.1));
                *states.borrow_mut() = Some((width, items));
                let measured = Rc::clone(&measured);
                Column(Modifier::empty(), ColumnSpec::default(), move || {
                    for item in items.get() {
                        with_key(&item, || Item(item, width, Rc::clone(&measured)));
                    }
                });
            }
        });
        let (width, items) = states.borrow_mut().take().expect("the states");
        let mut page = Self {
            composition,
            width,
            items,
            measured,
        };
        assert_eq!(page.lay_out(), shown, "the first layout");
        page
    }

    fn recompose(&mut self) {
        while self
            .composition
            .process_invalid_scopes()
            .expect("recompose")
        {}
    }

    // The items that the next layout measures, in order.
    fn lay_out(&mut self) -> Vec<u32> {
        self.recompose();
        let layout = layout_composition(&mut self.composition, VIEWPORT);
        for child in &layout.root().children {
            assert_eq!(child.rect.width, self.width.get(), "the width of each item");
        }
        let mut measured = self.measured.take();
        measured.sort_unstable();
        measured
    }
}

#[test]
fn a_change_measures_the_readers_that_stay_and_those_that_came() {
    let mut page = Page::new(&[0, 1, 2, 3]);
    page.width.set(20.0);
    assert_eq!(page.lay_out(), [0, 1, 2, 3]);

    page.items.set(vec![0, 3, 4]);
    assert!(page.lay_out().contains(&4), "the new item measures");
    page.width.set(30.0);
    assert_eq!(page.lay_out(), [0, 3, 4]);

    page.items.set(vec![4, 5, 6, 7]);
    page.width.set(40.0);
    assert_eq!(
        page.lay_out(),
        [4, 5, 6, 7],
        "a change before the readers leave"
    );

    page.items.set(vec![5, 7]);
    page.recompose();
    page.width.set(50.0);
    assert_eq!(page.lay_out(), [5, 7], "a change after the readers left");
    page.width.set(60.0);
    assert_eq!(page.lay_out(), [5, 7]);
}

#[test]
fn a_change_measures_the_readers_that_stay_after_many_left() {
    let shown: Vec<u32> = (0..32).collect();
    let mut page = Page::new(&shown);
    let stay: Vec<u32> = (0..32).step_by(3).collect();
    page.items.set(stay.clone());
    page.lay_out();
    page.width.set(20.0);
    assert_eq!(page.lay_out(), stay);

    let mixed: Vec<u32> = (0..32).step_by(2).collect();
    page.items.set(mixed.clone());
    page.recompose();
    page.width.set(30.0);
    assert_eq!(page.lay_out(), mixed);
    page.width.set(40.0);
    assert_eq!(page.lay_out(), mixed);
}

#[test]
fn readers_come_back_after_all_have_left() {
    let mut page = Page::new(&[0, 1]);
    page.items.set(Vec::new());
    assert_eq!(page.lay_out(), [0; 0]);
    page.width.set(20.0);
    assert_eq!(page.lay_out(), [0; 0], "nobody reads the state");
    page.items.set(vec![1, 2]);
    assert_eq!(page.lay_out(), [1, 2]);
    page.width.set(30.0);
    assert_eq!(page.lay_out(), [1, 2]);
}

#[test]
fn a_change_measures_no_item_that_stopped_reading() {
    for count in [3, 12] {
        let shown: Vec<u32> = (0..count).collect();
        let mut page = Page::new(&shown);
        page.width.takes_shared.set(false);
        assert_eq!(page.lay_out(), shown);
        page.width.set(20.0);
        assert_eq!(
            page.lay_out(),
            [0; 0],
            "{count} items read the state no more"
        );
        page.width.takes_shared.set(true);
        assert_eq!(page.lay_out(), shown);
        page.width.set(30.0);
        assert_eq!(page.lay_out(), shown);
    }
}
