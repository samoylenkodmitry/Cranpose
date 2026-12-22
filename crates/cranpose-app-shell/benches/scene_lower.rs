//! Amplifies fresh scene lowering (`read_placed_node_data`, solid background
//! spans, `ShapeChunks` chunk pre-sizing, `SpanPool` fresh appends, owned leaf
//! lowering, and window-geometry sink gating) over a dense wall-like tile grid.

use std::hint::black_box;

use cranpose_core::{Composition, MemoryApplier, location_key};
use cranpose_render_common::graph_scene::Scene;
use cranpose_ui::{
    AppContext, Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Row, RowSpec, Size, Text,
    TextStyle, composable,
    layout::{MeasureLayoutOptions, measure_layout_with_options},
};

#[path = "support/steady_cli.rs"]
mod steady_cli;

use steady_cli::{LedgerRegion, OutputFormat, SteadyCliConfig, print_steady_report, time_steady};

const GRID_ROWS: usize = 24;
const GRID_COLS: usize = 24;

#[composable]
fn TileGrid(rows: usize, cols: usize) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        for r in 0..rows {
            Row(Modifier::empty(), RowSpec::default(), move || {
                for c in 0..cols {
                    let shade = ((r * cols + c) % 16) as f32 / 16.0;
                    Box(
                        Modifier::empty().size_points(12.0, 12.0).background(Color(
                            0.15 + shade * 0.5,
                            0.25,
                            0.45,
                            1.0,
                        )),
                        BoxSpec::default(),
                        move || {
                            Column(Modifier::empty(), ColumnSpec::default(), move || {
                                Box(
                                    Modifier::empty().size_points(8.0, 4.0).background(Color(
                                        0.8,
                                        0.6 - shade * 0.3,
                                        0.2,
                                        1.0,
                                    )),
                                    BoxSpec::default(),
                                    || {},
                                );
                                Text("A", Modifier::empty(), TextStyle::default());
                            });
                        },
                    );
                }
            });
        }
    });
}

fn lower_once(composition: &mut Composition<MemoryApplier>) {
    let root = composition.root().expect("composition root");
    let applier = composition.applier_handle();
    let mut scene = Scene::default();
    scene.rebuild_from_applier(&mut applier.borrow(), root);
    black_box(&scene);
}

#[inline(never)]
fn steady_frames(composition: &mut Composition<MemoryApplier>, frames: usize) {
    for _ in 0..frames {
        lower_once(composition);
    }
}

fn main() {
    let config = SteadyCliConfig::from_args(16, 128);
    let app_context = AppContext::new();
    app_context.enter(|| {
        let start_region = LedgerRegion::new();
        let mut composition = Composition::new(MemoryApplier::new());
        composition
            .render(location_key(file!(), line!(), column!()), || {
                TileGrid(GRID_ROWS, GRID_COLS);
            })
            .expect("initial composition");
        let root = composition.root().expect("composition root");
        let handle = composition.runtime_handle();
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(handle);
        measure_layout_with_options(
            &applier,
            root,
            Size::new(360.0, 2000.0),
            MeasureLayoutOptions {
                collect_semantics: false,
                build_layout_tree: false,
            },
        )
        .expect("layout pass");
        applier.borrow().clear_runtime_handle();
        let started = start_region.change();

        for _ in 0..config.warmup {
            lower_once(&mut composition);
        }

        let ((), steady, elapsed_ns) =
            time_steady(|| steady_frames(&mut composition, config.frames));
        black_box(&mut composition);

        if config.output == OutputFormat::SteadyLedger {
            std::mem::forget(composition);
        }
        print_steady_report("scene_lower", &config, &started, &steady, elapsed_ns);
    });
}
