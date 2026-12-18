//! Amplifies layout cost for `SubcomposeLayoutNode` modifier chains, wrapped
//! `LazyRow` lists, scrolling `WearScalingLazyColumn` lists with unplaced
//! offscreen measured rows and dense `LayoutNode` modifier chains under
//! per-frame relayout. Supports standalone JSON output (`--case=... --frames=...`)
//! and `--steady-ledger` for `scripts/perf/steady_ledger.sh`.

#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements and steady-ledger phase markers"
)]

use std::{alloc::System, cell::RefCell, hint::black_box, rc::Rc, time::Instant};

use cranpose_core::{Composition, MemoryApplier, location_key};
use cranpose_ui::{
    AppContext, Box, BoxSpec, BoxWithConstraints, Column, ColumnSpec, LazyItems, LazyListScope,
    LazyListState, LazyRow, LazyRowSpec, Modifier, Size, composable,
    layout::{MeasureLayoutOptions, measure_layout_with_options},
    rememberLazyListState,
    round_scaling_list::CentreAnchor,
    widgets::wear::{
        WearScalingLazyColumn, WearScalingLazyColumnSpec, WearScalingListState,
        rememberWearScalingListState,
    },
};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[path = "support/ledger_phase.rs"]
mod ledger_phase;
use ledger_phase::begin_ledger_phase;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const SUBCOMPOSE_COUNT: usize = 128;
const LAZY_ROW_COUNT: usize = 32;
const LAZY_ITEMS_PER_ROW: usize = 16;
const WEAR_LIST_COUNT: usize = 8;
const WEAR_ITEMS_PER_LIST: usize = 32;
const MODIFIER_NODE_COUNT: usize = 1024;
const DEFAULT_WARMUP: usize = 16;
const DEFAULT_FRAMES: usize = 256;
// Divides the steady ledger's 60-frame window evenly so warmup and steady
// phases end at the same width and scroll phase.
const WIDTH_CYCLE: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Case {
    SubcomposeModifiers,
    LazyRowsBounded,
    WearScalingListScroll,
    LayoutModifierChain,
}

impl Case {
    const ALL: [Self; 4] = [
        Self::SubcomposeModifiers,
        Self::LazyRowsBounded,
        Self::WearScalingListScroll,
        Self::LayoutModifierChain,
    ];

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "subcompose_modifiers" => Some(Self::SubcomposeModifiers),
            "lazy_rows_bounded" => Some(Self::LazyRowsBounded),
            "wear_scaling_list_scroll" => Some(Self::WearScalingListScroll),
            "layout_modifier_chain" => Some(Self::LayoutModifierChain),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::SubcomposeModifiers => "subcompose_modifiers",
            Self::LazyRowsBounded => "lazy_rows_bounded",
            Self::WearScalingListScroll => "wear_scaling_list_scroll",
            Self::LayoutModifierChain => "layout_modifier_chain",
        }
    }
}

enum ScrollStates {
    None,
    Lazy(Vec<LazyListState>),
    Wear(Vec<WearScalingListState>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Json,
    SteadyLedger,
}

struct Config {
    case: Option<Case>,
    warmup: usize,
    frames: usize,
    output: OutputFormat,
}

impl Config {
    fn from_args() -> Self {
        let mut case = None;
        let mut warmup = DEFAULT_WARMUP;
        let mut frames = DEFAULT_FRAMES;
        let mut output = OutputFormat::Json;

        for arg in std::env::args().skip(1) {
            if arg == "--steady-ledger" {
                output = OutputFormat::SteadyLedger;
            } else if let Some(value) = arg.strip_prefix("--case=") {
                case = Some(Case::parse(value).unwrap_or_else(|| {
                    panic!("unknown subcompose_chain case: {value}");
                }));
            } else if let Some(value) = arg.strip_prefix("--warmup=") {
                warmup = value.parse().expect("valid --warmup=<usize>");
            } else if let Some(value) = arg.strip_prefix("--frames=") {
                frames = value.parse().expect("valid --frames=<usize>");
            }
        }
        Self {
            case,
            warmup,
            frames,
            output,
        }
    }
}

#[composable]
fn SubcomposeModifiersScene(count: usize) {
    Column(
        Modifier::empty().fill_max_size(),
        ColumnSpec::default(),
        move || {
            for _ in 0..count {
                BoxWithConstraints(
                    Modifier::empty()
                        .fill_max_width()
                        .padding(2.0)
                        .size_in(Size::new(0.0, 12.0), Size::new(f32::INFINITY, 20.0)),
                    move |_scope| {
                        Box(
                            Modifier::empty().fill_max_width().height(16.0),
                            BoxSpec::default(),
                            || {},
                        );
                    },
                );
            }
        },
    );
}

#[composable]
fn LazyRowsBoundedScene(
    rows: usize,
    items: usize,
    states_capture: Rc<RefCell<Vec<LazyListState>>>,
) {
    Column(
        Modifier::empty().fill_max_size(),
        ColumnSpec::default(),
        move || {
            for _ in 0..rows {
                let state = rememberLazyListState();
                states_capture.borrow_mut().push(state);
                LazyRow(
                    Modifier::empty().fill_max_width().padding(2.0).height(24.0),
                    state,
                    LazyRowSpec::default(),
                    move |scope| {
                        scope.items(LazyItems::new(items).key(|i| i as u64), move |_| {
                            Box(
                                Modifier::empty().width(48.0).height(20.0),
                                BoxSpec::default(),
                                || {},
                            );
                        });
                    },
                );
            }
        },
    );
}

#[composable]
fn WearScalingListScrollScene(
    lists: usize,
    items: usize,
    states_capture: Rc<RefCell<Vec<WearScalingListState>>>,
) {
    Column(
        Modifier::empty().fill_max_size(),
        ColumnSpec::default(),
        move || {
            for _ in 0..lists {
                let state = rememberWearScalingListState(CentreAnchor {
                    index: items / 2,
                    offset: 0.0,
                });
                states_capture.borrow_mut().push(state);
                WearScalingLazyColumn(
                    Modifier::empty().width(200.0).height(200.0),
                    state,
                    WearScalingLazyColumnSpec::default(),
                    move |scope| {
                        scope.items(LazyItems::new(items).key(|i| i as u64), move |_| {
                            Box(
                                Modifier::empty().fill_max_width().height(48.0),
                                BoxSpec::default(),
                                || {},
                            );
                        });
                    },
                );
            }
        },
    );
}

#[composable]
fn LayoutModifierChainScene(count: usize) {
    Column(
        Modifier::empty().fill_max_size(),
        ColumnSpec::default(),
        move || {
            for _ in 0..count {
                Box(
                    Modifier::empty()
                        .fill_max_width()
                        .padding(1.0)
                        .size_in(Size::new(0.0, 2.0), Size::new(f32::INFINITY, 6.0)),
                    BoxSpec::default(),
                    || {},
                );
            }
        },
    );
}

fn measure_once(composition: &mut Composition<MemoryApplier>, width: f32) {
    let root = composition.root().expect("composition root");
    let handle = composition.runtime_handle();
    let mut applier = composition.applier_mut();
    applier.set_runtime_handle(handle);
    measure_layout_with_options(
        &mut applier,
        root,
        Size::new(width, 2000.0),
        MeasureLayoutOptions {
            collect_semantics: false,
            build_layout_tree: false,
        },
    )
    .expect("layout pass");
    applier.clear_runtime_handle();
}

fn step_frame(composition: &mut Composition<MemoryApplier>, states: &ScrollStates, frame: usize) {
    let width = 360.0 + ((frame % WIDTH_CYCLE) as f32) * 2.0;
    let scrolled = match states {
        ScrollStates::None => false,
        ScrollStates::Lazy(states) => {
            let delta = if frame.is_multiple_of(2) { -0.5 } else { 0.5 };
            for state in states {
                let _ = state.dispatch_scroll_delta(delta);
            }
            true
        }
        ScrollStates::Wear(states) => {
            let delta = if frame.is_multiple_of(2) { -6.0 } else { 6.0 };
            for state in states {
                let _consumed = state.scroll_by(delta);
            }
            true
        }
    };
    if scrolled {
        while composition
            .process_invalid_scopes()
            .expect("scroll recomposition")
        {}
    }
    measure_once(composition, width);
}

#[inline(never)]
fn steady_frames(
    composition: &mut Composition<MemoryApplier>,
    states: &ScrollStates,
    start_frame: usize,
    frames: usize,
) {
    for offset in 0..frames {
        step_frame(composition, states, start_frame + offset);
    }
}

fn assert_wear_scaling_window(
    states: &[WearScalingListState],
    completed_frames: usize,
    phase: &str,
) {
    let expected_anchor = WEAR_ITEMS_PER_LIST / 2;
    let expected_offset = if completed_frames.is_multiple_of(2) {
        0.0
    } else {
        -6.0
    };
    let beyond_bounds = WearScalingLazyColumnSpec::default().beyond_bounds_item_count;
    assert_eq!(
        states.len(),
        WEAR_LIST_COUNT,
        "{phase}: expected {WEAR_LIST_COUNT} wear scaling lists, got {}",
        states.len()
    );
    for (list_index, state) in states.iter().enumerate() {
        let anchor = state.anchor();
        assert_eq!(
            anchor.index, expected_anchor,
            "{phase}: list {list_index} drifted from anchor {expected_anchor} to {anchor:?}"
        );
        assert!(
            (anchor.offset - expected_offset).abs() <= 0.01,
            "{phase}: list {list_index} expected offset {expected_offset}, got {anchor:?}"
        );
        let info = state.layout_info();
        let visible = state.visible_items();
        let first = visible.first().expect("first visible wear item").index;
        let last = visible.last().expect("last visible wear item").index;
        assert!(
            state.can_scroll_backward() && state.can_scroll_forward(),
            "{phase}: list {list_index} reached an edge (first={first}, last={last}, info={info:?})"
        );
        assert_eq!(
            info.visible,
            visible.len(),
            "{phase}: list {list_index} visible count mismatch ({info:?})"
        );
        assert!(
            first < anchor.index && anchor.index < last,
            "{phase}: list {list_index} anchor {} outside visible span {first}..={last}",
            anchor.index
        );
        assert!(
            first >= beyond_bounds && last + beyond_bounds < info.item_count,
            "{phase}: list {list_index} lacks {beyond_bounds} rows beyond both edges (first={first}, last={last}, count={})",
            info.item_count
        );
        assert_eq!(
            info.composed,
            info.visible + beyond_bounds * 2,
            "{phase}: list {list_index} expected {beyond_bounds} unplaced measured rows past each edge (composed={}, visible={})",
            info.composed,
            info.visible
        );
    }
}

fn begin_phase(output: OutputFormat, phase: &str) {
    if output == OutputFormat::SteadyLedger {
        begin_ledger_phase(phase);
    }
}

fn run_case(case: Case, config: &Config) {
    let app_context = AppContext::new();
    let lazy_capture: Rc<RefCell<Vec<LazyListState>>> = Rc::new(RefCell::new(Vec::new()));
    let wear_capture: Rc<RefCell<Vec<WearScalingListState>>> = Rc::new(RefCell::new(Vec::new()));
    let lazy_sink = Rc::clone(&lazy_capture);
    let wear_sink = Rc::clone(&wear_capture);

    app_context.enter(|| {
        begin_phase(config.output, "start");
        let start_region = Region::new(GLOBAL);
        let mut composition = Composition::new(MemoryApplier::new());
        composition
            .render(location_key(file!(), line!(), column!()), || match case {
                Case::SubcomposeModifiers => SubcomposeModifiersScene(SUBCOMPOSE_COUNT),
                Case::LazyRowsBounded => {
                    LazyRowsBoundedScene(LAZY_ROW_COUNT, LAZY_ITEMS_PER_ROW, Rc::clone(&lazy_sink));
                }
                Case::WearScalingListScroll => {
                    WearScalingListScrollScene(
                        WEAR_LIST_COUNT,
                        WEAR_ITEMS_PER_LIST,
                        Rc::clone(&wear_sink),
                    );
                }
                Case::LayoutModifierChain => LayoutModifierChainScene(MODIFIER_NODE_COUNT),
            })
            .expect("initial composition");
        measure_once(&mut composition, 360.0);
        let started = start_region.change();
        let states = match case {
            Case::LazyRowsBounded => ScrollStates::Lazy(lazy_capture.borrow().clone()),
            Case::WearScalingListScroll => ScrollStates::Wear(wear_capture.borrow().clone()),
            Case::SubcomposeModifiers | Case::LayoutModifierChain => ScrollStates::None,
        };

        begin_phase(config.output, "warmup");
        for frame in 0..config.warmup {
            step_frame(&mut composition, &states, frame);
        }
        if let ScrollStates::Wear(list_states) = &states {
            assert_wear_scaling_window(list_states, config.warmup, "after warmup");
        }

        begin_phase(config.output, "steady");
        let steady_region = Region::new(GLOBAL);
        let started_at = Instant::now();
        steady_frames(&mut composition, &states, config.warmup, config.frames);
        let elapsed_ns = started_at.elapsed().as_nanos();
        let steady = steady_region.change();
        begin_phase(config.output, "end");
        if let ScrollStates::Wear(list_states) = &states {
            assert_wear_scaling_window(list_states, config.warmup + config.frames, "after steady");
        }
        black_box(&mut composition);

        match config.output {
            OutputFormat::SteadyLedger => {
                std::mem::forget(composition);
                std::mem::forget(states);
                let held = GLOBAL.stats();
                // A realloc's growth or shrink is in the allocated or
                // deallocated bytes already.
                let live_bytes = held.bytes_allocated as i128 - held.bytes_deallocated as i128;
                println!(
                    "steady_frames warmup={} frames={} start_malloc={} start_realloc={} \
                     start_free={} nodes=0 malloc={} realloc={} free={} live_bytes={live_bytes}",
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
                    "{{\"benchmark\":\"subcompose_chain\",\"case\":\"{}\",\"frames\":{},\"allocations\":{},\"bytes_allocated\":{},\"elapsed_ns\":{},\"ns_per_frame\":{}}}",
                    case.name(),
                    config.frames,
                    steady.allocations,
                    steady.bytes_allocated,
                    elapsed_ns,
                    ns_per_frame,
                );
            }
        }
    });
}

fn main() {
    let config = Config::from_args();
    match config.case {
        Some(case) => run_case(case, &config),
        None => {
            for case in Case::ALL {
                run_case(case, &config);
            }
        }
    }
}
