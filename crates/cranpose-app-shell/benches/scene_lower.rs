//! Amplifies fresh scene lowering (`read_placed_node_data`, solid background
//! spans, `ShapeChunks` chunk pre-sizing, `SpanPool` fresh appends, owned leaf
//! lowering, and window-geometry sink gating) over a dense wall-like tile grid.
//! Supports standalone JSON output (`--frames=...`) and `--steady-ledger` for
//! `scripts/perf/steady_ledger.sh`.

#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements and steady-ledger phase markers"
)]

use std::{hint::black_box, time::Instant};

use cranpose_core::{Composition, MemoryApplier, location_key};
use cranpose_render_common::graph_scene::Scene;
use cranpose_ui::{
    AppContext, Box, BoxSpec, Color, Column, ColumnSpec, Modifier, Row, RowSpec, Size, Text,
    TextStyle, composable,
    layout::{MeasureLayoutOptions, measure_layout_with_options},
};

#[path = "support/ledger_alloc.rs"]
mod ledger_alloc;
use ledger_alloc::{LEDGER, LedgerRegion, PhaseCalls};

const DEFAULT_WARMUP: usize = 16;
const DEFAULT_FRAMES: usize = 128;
const GRID_ROWS: usize = 24;
const GRID_COLS: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Json,
    SteadyLedger,
}

struct Config {
    warmup: usize,
    frames: usize,
    output: OutputFormat,
}

impl Config {
    fn from_args() -> Self {
        let mut warmup = DEFAULT_WARMUP;
        let mut frames = DEFAULT_FRAMES;
        let mut output = OutputFormat::Json;
        for arg in std::env::args().skip(1) {
            if arg == "--steady-ledger" {
                output = OutputFormat::SteadyLedger;
            } else if let Some(value) = arg.strip_prefix("--warmup=") {
                warmup = value.parse().expect("valid --warmup=<usize>");
            } else if let Some(value) = arg.strip_prefix("--frames=") {
                frames = value.parse().expect("valid --frames=<usize>");
            }
        }
        Self {
            warmup,
            frames,
            output,
        }
    }
}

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
    let mut applier = composition.applier_mut();
    let mut scene = Scene::default();
    scene.rebuild_from_applier(&mut applier, root);
    black_box(&scene);
}

#[inline(never)]
fn steady_frames(composition: &mut Composition<MemoryApplier>, frames: usize) {
    for _ in 0..frames {
        lower_once(composition);
    }
}

fn main() {
    let config = Config::from_args();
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
        let mut applier = composition.applier_mut();
        applier.set_runtime_handle(handle);
        measure_layout_with_options(
            &mut applier,
            root,
            Size::new(360.0, 2000.0),
            MeasureLayoutOptions {
                collect_semantics: false,
                build_layout_tree: false,
            },
        )
        .expect("layout pass");
        applier.clear_runtime_handle();
        drop(applier);
        let PhaseCalls {
            stats: started,
            realloc_kept: start_kept,
        } = start_region.change();

        for _ in 0..config.warmup {
            lower_once(&mut composition);
        }

        let steady_region = LedgerRegion::new();
        let started_at = Instant::now();
        steady_frames(&mut composition, config.frames);
        let elapsed_ns = started_at.elapsed().as_nanos();
        let PhaseCalls {
            stats: steady,
            realloc_kept: steady_kept,
        } = steady_region.change();
        black_box(&mut composition);

        match config.output {
            OutputFormat::SteadyLedger => {
                std::mem::forget(composition);
                let held = LEDGER.stats();
                let live_bytes = held.bytes_allocated as i128 - held.bytes_deallocated as i128;
                println!(
                    "steady_frames warmup={} frames={} start_malloc={} start_realloc={}                      start_free={} start_realloc_kept={start_kept} nodes=0 malloc={} realloc={} free={}                      realloc_kept={steady_kept} live_bytes={live_bytes}",
                    config.warmup,
                    config.frames,
                    started.allocations,
                    started.reallocations,
                    started.deallocations,
                    steady.allocations,
                    steady.reallocations,
                    steady.deallocations,
                );
            }
            OutputFormat::Json => {
                let ns_per_frame = if config.frames > 0 {
                    elapsed_ns / config.frames as u128
                } else {
                    0
                };
                println!(
                    "{{\"benchmark\":\"scene_lower\",\"frames\":{},\"allocations\":{},\"bytes_allocated\":{},\"elapsed_ns\":{elapsed_ns},\"ns_per_frame\":{ns_per_frame}}}",
                    config.frames, steady.allocations, steady.bytes_allocated,
                );
            }
        }
    });
}
