// 512 multi-line wrapped plain texts resized across alternating widths each
// frame, gating `NodeCache` inline holds and `ColdMeasurements` lookup/update
// overhead at O(N).

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{Composition, MemoryApplier, location_key, with_key};
use cranpose_macros::composable;
use cranpose_ui::{
    AppContext, Column, ColumnSpec, Modifier, Size, Text, TextStyle,
    layout::{MeasureLayoutOptions, measure_layout_with_options},
};

const WRAPPED_TEXT_COUNT: usize = 512;

#[composable]
fn WrappedTextsResizeScene(count: usize) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for index in 0..count {
            with_key(&index, || {
                Text(
                    format!("Text {index} takes two lines or three at this width"),
                    Modifier::empty(),
                    TextStyle::default(),
                );
            });
        }
    });
}

pub(crate) struct WrappedTextsResize {
    composition: RefCell<Composition<MemoryApplier>>,
    app_context: Rc<AppContext>,
    frame: Cell<usize>,
}

impl WrappedTextsResize {
    pub(crate) fn new() -> Self {
        let app_context = AppContext::new();
        let mut composition = Composition::new(MemoryApplier::new());
        app_context.enter(|| {
            composition
                .render(location_key(file!(), line!(), column!()), || {
                    WrappedTextsResizeScene(WRAPPED_TEXT_COUNT);
                })
                .expect("initial wrapped-texts-resize composition");
        });
        let bench = Self {
            composition: RefCell::new(composition),
            app_context,
            frame: Cell::new(0),
        };
        bench.measure_width(200.0);
        bench
    }

    fn measure_width(&self, width: f32) {
        let composition = self.composition.borrow();
        let root = composition.root().expect("composition root");
        let handle = composition.runtime_handle();
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(handle);
        self.app_context.enter(|| {
            measure_layout_with_options(
                &applier,
                root,
                Size::new(width, 1.0e7),
                MeasureLayoutOptions {
                    collect_semantics: false,
                    build_layout_tree: false,
                },
            )
            .expect("wrapped-texts-resize layout");
        });
        applier.borrow().clear_runtime_handle();
    }

    pub(crate) fn step(&self) {
        let frame = self.frame.get();
        self.frame.set(frame + 1);
        let width = if frame.is_multiple_of(2) {
            260.0
        } else {
            200.0
        };
        self.measure_width(width);
    }
}
