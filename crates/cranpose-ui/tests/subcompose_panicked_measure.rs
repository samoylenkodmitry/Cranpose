// What a subcomposition holds after its measure policy panicked.

use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
};

use cranpose_core::{Composition, MemoryApplier, SlotId, location_key};
use cranpose_ui::{
    AppContext, Box, BoxSpec, MeasureResult, Modifier, Placement, Size, SubcomposeLayout,
    SubcomposeMeasureScope,
};

use super::subcompose_disposal::measure_layout;

struct Held(Rc<Cell<usize>>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn content_keeps_what_it_remembers_after_a_measure_that_panicked() {
    let (made, dropped) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let panics = Rc::new(Cell::new(false));
    let context = AppContext::new();
    let mut composition = Composition::new(MemoryApplier::new());
    let render = |composition: &mut Composition<MemoryApplier>| {
        let (made, dropped) = (Rc::clone(&made), Rc::clone(&dropped));
        let panics = Rc::clone(&panics);
        context
            .enter(|| {
                composition.render(location_key(file!(), line!(), column!()), move || {
                    let (made, dropped) = (Rc::clone(&made), Rc::clone(&dropped));
                    let panics = Rc::clone(&panics);
                    SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                        let (made, dropped) = (Rc::clone(&made), Rc::clone(&dropped));
                        let children = scope.subcompose(SlotId::new(0), (), move || {
                            cranpose_core::remember(|| {
                                made.set(made.get() + 1);
                                Held(Rc::clone(&dropped))
                            });
                            Box(Modifier::empty(), BoxSpec::default(), || {});
                        });
                        assert!(!panics.get(), "the policy fails after its content composed");
                        let placements = children
                            .into_iter()
                            .map(|child| {
                                let placeable = scope.measure(child, constraints);
                                Placement::new(placeable.node_id(), 0.0, 0.0, 0.0)
                            })
                            .collect();
                        MeasureResult::new(Size::new(10.0, 10.0), placements)
                    });
                })
            })
            .expect("subcompose composition");
    };

    render(&mut composition);
    measure_layout(&context, &mut composition);
    assert_eq!((made.get(), dropped.get()), (1, 0));

    panics.set(true);
    render(&mut composition);
    let measured = catch_unwind(AssertUnwindSafe(|| {
        measure_layout(&context, &mut composition);
    }));
    assert!(measured.is_err(), "the policy panicked");

    panics.set(false);
    render(&mut composition);
    measure_layout(&context, &mut composition);
    assert_eq!((made.get(), dropped.get()), (1, 0));
}
