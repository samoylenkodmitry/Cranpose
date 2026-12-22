//! Amplifies `LayoutParts` allocation/retirement, `ChildSpanPool` binding and
//! rebinding, and `LayoutNodeRegistry` registration over a dense nested tree.

use std::hint::black_box;

use cranpose_core::{Composition, MemoryApplier, location_key};
use cranpose_ui::{
    AppContext, Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Row, RowSpec, Size, composable,
    layout::{MeasureLayoutOptions, measure_layout_with_options},
};

#[path = "support/steady_cli.rs"]
mod steady_cli;

use steady_cli::{LedgerRegion, SteadyCliConfig, print_steady_report, time_steady};

const GRID_ROWS: usize = 12;
const GRID_COLS: usize = 12;

#[composable]
fn DenseTree(rows: usize, cols: usize) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for r in 0..rows {
            Row(Modifier::empty(), RowSpec::default(), move || {
                for c in 0..cols {
                    let shade = ((r * cols + c) % 16) as f32 / 16.0;
                    Box(
                        Modifier::empty()
                            .size_points(12.0, 12.0)
                            .padding(1.0)
                            .background(Color(0.15 + shade * 0.5, 0.25, 0.45, 1.0)),
                        BoxSpec::default(),
                        move || {
                            Column(Modifier::empty(), ColumnSpec::default(), move || {
                                Box(
                                    Modifier::empty().size_points(8.0, 4.0),
                                    BoxSpec::default(),
                                    || {},
                                );
                                Box(
                                    Modifier::empty().size_points(6.0, 3.0),
                                    BoxSpec::default(),
                                    || {},
                                );
                            });
                        },
                    );
                }
            });
        }
    });
}

fn run_once() {
    let mut composition = Composition::new(MemoryApplier::new());
    composition
        .render(location_key(file!(), line!(), column!()), || {
            DenseTree(GRID_ROWS, GRID_COLS);
        })
        .expect("tree composition");
    let root = composition.root().expect("composition root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    let options = MeasureLayoutOptions {
        collect_semantics: false,
        build_layout_tree: false,
    };
    applier.borrow().set_runtime_handle(handle);
    let first = measure_layout_with_options(&applier, root, Size::new(320.0, 2000.0), options)
        .expect("first measure");
    let second = measure_layout_with_options(&applier, root, Size::new(340.0, 2000.0), options)
        .expect("second measure");
    applier.borrow().clear_runtime_handle();
    black_box((first.root_size(), second.root_size()));
    drop(composition);
}

#[inline(never)]
fn steady_frames(frames: usize) {
    for _ in 0..frames {
        run_once();
    }
}

fn main() {
    let config = SteadyCliConfig::from_args(16, 60);
    let app_context = AppContext::new();
    app_context.enter(|| {
        let start_region = LedgerRegion::new();
        run_once();
        let started = start_region.change();

        for _ in 0..config.warmup {
            run_once();
        }

        let ((), steady, elapsed_ns) = time_steady(|| steady_frames(config.frames));
        print_steady_report("layout_parts_tree", &config, &started, &steady, elapsed_ns);
    });
}
