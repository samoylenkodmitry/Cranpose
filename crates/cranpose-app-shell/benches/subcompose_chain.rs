//! Amplifies layout cost for `SubcomposeLayoutNode` modifier chains, wrapped
//! `LazyRow` lists, scrolling `WearScalingLazyColumn` lists with unplaced
//! offscreen measured rows, dense `LayoutNode` modifier chains under
//! per-frame relayout, nested columns that each gain a child at once and
//! subcompose layouts that measure each frame a row of children that keep
//! their measures.
//! Supports standalone JSON output (`--case=... --frames=...`)
//! and `--steady-ledger` for `scripts/perf/steady_ledger.sh`.

#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a benchmark prints its measurements and steady-ledger phase markers"
)]

use std::{
    cell::{Cell, RefCell},
    hint::black_box,
    rc::Rc,
    time::Instant,
};

use cranpose_core::{
    ApplierHost, Composer, Composition, ConcreteApplierHost, DefaultScheduler, MemoryApplier,
    MutableState, Phase, Runtime, SlotId, SlotTable, SlotsHost, SubcomposeState, location_key,
    rememberMutableStateOf, scheduler_ref, with_key,
};
use cranpose_ui::{
    AppContext, Box, BoxSpec, BoxWithConstraints, Column, ColumnSpec, LazyItems, LazyListScope,
    LazyListState, LazyRow, LazyRowSpec, Modifier, Placement, Size, SubcomposeLayout,
    SubcomposeLayoutScope, SubcomposeMeasureScope, composable,
    layout::{MeasureLayoutOptions, measure_layout_with_options},
    rememberLazyListState,
    round_scaling_list::CentreAnchor,
    take_geometry_scene_nodes, take_geometry_scene_nodes_into,
    widgets::wear::{
        WearScalingLazyColumn, WearScalingLazyColumnSpec, WearScalingListState,
        rememberWearScalingListState,
    },
};

#[path = "support/ledger_alloc.rs"]
mod ledger_alloc;
use ledger_alloc::{LEDGER, LedgerRegion, PhaseCalls};

const SUBCOMPOSE_COUNT: usize = 128;
const LAZY_ROW_COUNT: usize = 32;
const LAZY_ITEMS_PER_ROW: usize = 16;
const WEAR_LIST_COUNT: usize = 8;
const WEAR_ITEMS_PER_LIST: usize = 32;
const MODIFIER_NODE_COUNT: usize = 1024;
const GROWING_DEPTH: usize = 40;
const GROWING_CHILDREN: usize = 512;
const KEPT_PARENT_COUNT: usize = 64;
const KEPT_CHILDREN: usize = 32;
const WIDE_CHILDREN: usize = 256;
const MEASURE_TOGGLE_ITEMS: usize = 64;
const MEASURE_TOGGLE_PAYLOAD_BYTES: usize = 256;
// The frame at which every growing column gains a child: inside the steady
// ledger's window, frames 60 to 119, and the default one.
const GROWING_FRAME: usize = 90;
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
    LayoutGrowingChildren,
    SubcomposeKeptChildren,
    SubcomposeFrontRows,
    SubcomposeWideChildren,
    MeasureSubcomposeToggle,
    LayoutResizeAndSettle,
    LayoutQuietPasses,
}

impl Case {
    const ALL: [Self; 11] = [
        Self::SubcomposeModifiers,
        Self::LazyRowsBounded,
        Self::WearScalingListScroll,
        Self::LayoutModifierChain,
        Self::LayoutGrowingChildren,
        Self::SubcomposeKeptChildren,
        Self::SubcomposeFrontRows,
        Self::SubcomposeWideChildren,
        Self::MeasureSubcomposeToggle,
        Self::LayoutResizeAndSettle,
        Self::LayoutQuietPasses,
    ];

    fn parse(raw: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|case| case.name() == raw)
    }

    fn name(self) -> &'static str {
        match self {
            Self::SubcomposeModifiers => "subcompose_modifiers",
            Self::LazyRowsBounded => "lazy_rows_bounded",
            Self::WearScalingListScroll => "wear_scaling_list_scroll",
            Self::LayoutModifierChain => "layout_modifier_chain",
            Self::LayoutGrowingChildren => "layout_growing_children",
            Self::SubcomposeKeptChildren => "subcompose_kept_children",
            Self::SubcomposeFrontRows => "subcompose_front_rows",
            Self::SubcomposeWideChildren => "subcompose_wide_children",
            Self::MeasureSubcomposeToggle => "subcompose_measure_toggle",
            Self::LayoutResizeAndSettle => "layout_resize_and_settle",
            Self::LayoutQuietPasses => "layout_quiet_passes",
        }
    }
}

enum ScrollStates {
    None,
    Lazy(Vec<LazyListState>),
    Wear(Vec<WearScalingListState>),
    // The child count of every growing column, at a constant width.
    Growing(MutableState<usize>),
    // The frame number, which the measure of every kept-children parent
    // reads, at a constant width.
    Tick(MutableState<usize>),
    // Measure-time subcomposition across active lazy list slots toggling keyed children.
    MeasureToggle(Box<MeasureToggleDriver>),
    ResizeAndSettle,
    QuietPasses,
}

struct MeasureToggleDriver {
    _runtime: Runtime,
    host: Rc<ConcreteApplierHost<MemoryApplier>>,
    composer: Composer,
    subcompose: RefCell<SubcomposeState>,
}

impl MeasureToggleDriver {
    fn new() -> Self {
        let host = Rc::new(ConcreteApplierHost::new(MemoryApplier::new()));
        let root_slots = Rc::new(SlotsHost::new(SlotTable::default()));
        let runtime = Runtime::new(scheduler_ref(DefaultScheduler));
        let applier: Rc<dyn ApplierHost> = Rc::<ConcreteApplierHost<MemoryApplier>>::clone(&host);
        let composer = Composer::new(root_slots, applier, runtime.handle(), None);
        composer.enter_phase(Phase::Measure);
        Self {
            _runtime: runtime,
            host,
            composer,
            subcompose: RefCell::new(SubcomposeState::default()),
        }
    }

    fn step(&self, frame: usize) {
        let mut state = self.subcompose.borrow_mut();
        state.begin_pass();
        self.composer.install(|composer| {
            for slot in 0..MEASURE_TOGGLE_ITEMS {
                let show_child = (frame + slot).is_multiple_of(2);
                let child_key = (frame as u64) * (MEASURE_TOGGLE_ITEMS as u64) + slot as u64;
                drop(composer.subcompose_measurement(
                    &mut state,
                    SlotId::new(slot as u64),
                    |composer| {
                        if show_child {
                            composer.with_key(&child_key, |composer| {
                                let _payload =
                                    composer.remember(|| vec![0u8; MEASURE_TOGGLE_PAYLOAD_BYTES]);
                                Box(
                                    Modifier::empty().width(48.0).height(20.0),
                                    BoxSpec::default(),
                                    || {},
                                );
                            });
                        }
                    },
                ));
            }
        });
        self.composer
            .apply_pending_commands()
            .expect("measure subcompose apply");
        let evicted = state.finish_pass();
        debug_assert!(evicted.nodes().is_empty(), "active slots must not evict");
        self.host.borrow_typed().end_recycle_frame();
    }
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
    children: Option<usize>,
    fresh: bool,
    output: OutputFormat,
}

impl Config {
    fn from_args() -> Self {
        let mut case = None;
        let mut warmup = DEFAULT_WARMUP;
        let mut frames = DEFAULT_FRAMES;
        let mut children = None;
        let mut fresh = false;
        let mut output = OutputFormat::Json;

        for arg in std::env::args().skip(1) {
            if arg == "--steady-ledger" {
                output = OutputFormat::SteadyLedger;
            } else if arg == "--fresh" {
                fresh = true;
            } else if let Some(value) = arg.strip_prefix("--case=") {
                case = Some(Case::parse(value).unwrap_or_else(|| {
                    panic!("unknown subcompose_chain case: {value}");
                }));
            } else if let Some(value) = arg.strip_prefix("--warmup=") {
                warmup = value.parse().expect("valid --warmup=<usize>");
            } else if let Some(value) = arg.strip_prefix("--frames=") {
                frames = value.parse().expect("valid --frames=<usize>");
            } else if let Some(value) = arg.strip_prefix("--children=") {
                children = Some(value.parse().expect("valid --children=<usize>"));
            }
        }
        Self {
            case,
            warmup,
            frames,
            children,
            fresh,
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

// `depth` columns nested inside one another, each holding the next one and
// `count` empty boxes, which take no room: a column that gains a box moves
// nothing, and measures, at its depth, more children than any column did.
#[composable]
fn GrowingChildrenScene(depth: usize, count: MutableState<usize>) {
    Column(Modifier::empty(), ColumnSpec::default(), move || {
        if depth > 1 {
            GrowingChildrenScene(depth - 1, count);
        }
        for _ in 0..count.get() {
            Box(Modifier::empty(), BoxSpec::default(), || {});
        }
    });
}

// `parents` subcompose layouts in a column, each measuring its `children`
// boxes in a row at its own constraints. Each parent's measure reads `tick`,
// which each frame sets: each frame measures every parent again, and each
// parent measures each of its children, which keeps its measure.
#[composable]
fn SubcomposeKeptChildrenScene(parents: usize, children: usize, tick: MutableState<usize>) {
    Column(
        Modifier::empty().fill_max_size(),
        ColumnSpec::default(),
        move || {
            for _ in 0..parents {
                SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
                    black_box(tick.get());
                    let row = scope.subcompose(SlotId::new(0), (), move || {
                        for _ in 0..children {
                            Box(
                                Modifier::empty().width(8.0).height(8.0),
                                BoxSpec::default(),
                                || {},
                            );
                        }
                    });
                    let mut width = 0.0;
                    let mut placements = Vec::with_capacity(row.len());
                    for child in row {
                        let placeable = scope.measure(child, constraints);
                        placements.push(Placement::new(placeable.node_id(), width, 0.0, 0.0));
                        width += placeable.width();
                    }
                    scope.layout(width, 8.0, placements)
                });
            }
        },
    );
}

// Each row gains or loses a leading box. Measuring the row before the
// next subcomposition applies a separate batch of commands for every row.
#[composable]
fn SubcomposeFrontRowsScene(tick: MutableState<usize>) {
    const ROWS: usize = 128;
    SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
        let step = tick.get();
        let mut placements = Vec::with_capacity(ROWS);
        let mut y = 0.0;
        for slot in 0..ROWS {
            let leading = (step + slot).is_multiple_of(2);
            let row = scope.subcompose(SlotId::new(slot as u64), leading, move || {
                Box(
                    Modifier::empty().height(8.0),
                    BoxSpec::default(),
                    move || {
                        if leading {
                            Box(Modifier::empty().width(8.0), BoxSpec::default(), || {});
                        }
                        Box(Modifier::empty().width(16.0), BoxSpec::default(), || {});
                    },
                );
            });
            for child in row {
                let item = scope.measure(child, constraints);
                placements.push(Placement::new(item.node_id(), 0.0, y, 0.0));
                y += item.height();
            }
        }
        scope.layout(16.0, y, placements)
    });
}

// One subcompose layout measuring `children` boxes in a single pass (> 64 to
// exercise the wide-pass index map). When `fresh` is set, tick 0 composes no
// children and each later tick keys new children so one pass measures `children`
// freshly constructed nodes.
#[composable]
fn SubcomposeWideChildrenScene(children: usize, fresh: bool, tick: MutableState<usize>) {
    SubcomposeLayout(Modifier::empty(), move |scope, constraints| {
        let step = tick.get();
        let row = if fresh && step == 0 {
            Vec::new()
        } else {
            scope.subcompose(SlotId::new(0), if fresh { step } else { 0 }, move || {
                for index in 0..children {
                    if fresh {
                        with_key(&(step, index), || {
                            Box(
                                Modifier::empty().width(8.0).height(8.0),
                                BoxSpec::default(),
                                || {},
                            );
                        });
                    } else {
                        Box(
                            Modifier::empty().width(8.0).height(8.0),
                            BoxSpec::default(),
                            || {},
                        );
                    }
                }
            })
        };
        let mut width = 0.0;
        let mut placements = Vec::with_capacity(row.len());
        for child in row {
            let placeable = scope.measure(child, constraints);
            placements.push(Placement::new(placeable.node_id(), width, 0.0, 0.0));
            width += placeable.width();
        }
        scope.layout(width, 8.0, placements)
    });
}

fn measure_once(composition: &mut Composition<MemoryApplier>, width: f32) {
    let root = composition.root().expect("composition root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    measure_layout_with_options(
        &applier,
        root,
        Size::new(width, 2000.0),
        MeasureLayoutOptions {
            collect_semantics: false,
            build_layout_tree: false,
        },
    )
    .expect("layout pass");
    applier.borrow().clear_runtime_handle();
}

fn step_frame(composition: &mut Composition<MemoryApplier>, states: &ScrollStates, frame: usize) {
    let mut width = 360.0 + ((frame % WIDTH_CYCLE) as f32) * 2.0;
    let scrolled = match states {
        ScrollStates::None => false,
        ScrollStates::QuietPasses => {
            // A small unchanged panel makes the cost of taking an empty
            // result visible. Each batch reuses one caller's output.
            let mut nodes = cranpose_ui::GeometrySceneNodes::default();
            for _ in 0..256 {
                measure_once(composition, 360.0);
                take_geometry_scene_nodes_into(&mut nodes);
                black_box(&nodes);
            }
            return;
        }
        ScrollStates::ResizeAndSettle => {
            // A frame drains the resized nodes and checks the same layout
            // once more. Its caller drops the empty result between frames.
            measure_once(composition, width);
            let mut nodes = take_geometry_scene_nodes();
            black_box(&nodes);
            measure_once(composition, width);
            take_geometry_scene_nodes_into(&mut nodes);
            black_box(nodes);
            return;
        }
        ScrollStates::Growing(count) => {
            width = 360.0;
            if frame == GROWING_FRAME {
                count.set(count.get() + 1);
            }
            true
        }
        ScrollStates::Tick(tick) => {
            width = 360.0;
            tick.set(frame + 1);
            true
        }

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
        ScrollStates::MeasureToggle(driver) => {
            driver.step(frame);
            return;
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

fn render_case_scene(
    case: Case,
    config: &Config,
    lazy_sink: &Rc<RefCell<Vec<LazyListState>>>,
    wear_sink: &Rc<RefCell<Vec<WearScalingListState>>>,
    count_sink: &Rc<Cell<Option<MutableState<usize>>>>,
) {
    match case {
        Case::SubcomposeModifiers => {
            SubcomposeModifiersScene(config.children.unwrap_or(SUBCOMPOSE_COUNT));
        }
        Case::LazyRowsBounded => {
            LazyRowsBoundedScene(LAZY_ROW_COUNT, LAZY_ITEMS_PER_ROW, Rc::clone(lazy_sink));
        }
        Case::WearScalingListScroll => {
            WearScalingListScrollScene(WEAR_LIST_COUNT, WEAR_ITEMS_PER_LIST, Rc::clone(wear_sink));
        }
        Case::LayoutModifierChain | Case::LayoutResizeAndSettle => {
            LayoutModifierChainScene(MODIFIER_NODE_COUNT);
        }
        Case::LayoutQuietPasses => LayoutModifierChainScene(1),
        Case::LayoutGrowingChildren => {
            let count = rememberMutableStateOf(|| GROWING_CHILDREN);
            count_sink.set(Some(count));
            GrowingChildrenScene(GROWING_DEPTH, count);
        }
        Case::SubcomposeKeptChildren | Case::SubcomposeFrontRows => {
            let tick = rememberMutableStateOf(|| 0);
            count_sink.set(Some(tick));
            if case == Case::SubcomposeFrontRows {
                SubcomposeFrontRowsScene(tick);
            } else {
                SubcomposeKeptChildrenScene(KEPT_PARENT_COUNT, KEPT_CHILDREN, tick);
            }
        }
        Case::SubcomposeWideChildren => {
            let tick = rememberMutableStateOf(|| 0);
            count_sink.set(Some(tick));
            SubcomposeWideChildrenScene(
                config.children.unwrap_or(WIDE_CHILDREN),
                config.fresh,
                tick,
            );
        }
        Case::MeasureSubcomposeToggle => {
            Box(Modifier::empty(), BoxSpec::default(), || {});
        }
    }
}

fn run_case(case: Case, config: &Config) {
    let app_context = AppContext::new();
    let lazy_capture: Rc<RefCell<Vec<LazyListState>>> = Rc::new(RefCell::new(Vec::new()));
    let wear_capture: Rc<RefCell<Vec<WearScalingListState>>> = Rc::new(RefCell::new(Vec::new()));
    let lazy_sink = Rc::clone(&lazy_capture);
    let wear_sink = Rc::clone(&wear_capture);
    let count_capture: Rc<Cell<Option<MutableState<usize>>>> = Rc::new(Cell::new(None));
    let count_sink = Rc::clone(&count_capture);

    app_context.enter(|| {
        let start_region = LedgerRegion::new();
        let mut composition = Composition::new(MemoryApplier::new());
        composition
            .render(location_key(file!(), line!(), column!()), || {
                render_case_scene(case, config, &lazy_sink, &wear_sink, &count_sink);
            })
            .expect("initial composition");
        measure_once(&mut composition, 360.0);
        let PhaseCalls {
        stats: started,
        realloc_kept: start_kept,
    } = start_region.change();
        let states = frame_states(case, &lazy_capture, &wear_capture, &count_capture);

        for frame in 0..config.warmup {
            step_frame(&mut composition, &states, frame);
        }
        if let ScrollStates::Wear(list_states) = &states {
            assert_wear_scaling_window(list_states, config.warmup, "after warmup");
        }

        let steady_region = LedgerRegion::new();
        let started_at = Instant::now();
        steady_frames(&mut composition, &states, config.warmup, config.frames);
        let elapsed_ns = started_at.elapsed().as_nanos();
        let PhaseCalls {
        stats: steady,
        realloc_kept: steady_kept,
    } = steady_region.change();
        if let ScrollStates::Wear(list_states) = &states {
            assert_wear_scaling_window(list_states, config.warmup + config.frames, "after steady");
        }
        black_box(&mut composition);

        match config.output {
            OutputFormat::SteadyLedger => {
                std::mem::forget(composition);
                std::mem::forget(states);
                let held = LEDGER.stats();
                // A realloc's growth or shrink is in the allocated or
                // deallocated bytes already.
                let live_bytes = held.bytes_allocated as i128 - held.bytes_deallocated as i128;
                println!(
                    "steady_frames warmup={} frames={} start_malloc={} start_realloc={} \
                     start_free={} start_realloc_kept={start_kept} nodes=0 malloc={} realloc={} free={} \
                 realloc_kept={steady_kept} live_bytes={live_bytes}",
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

// The states the frames of `case` drive, which its scene's composition
// handed to the captures.
fn frame_states(
    case: Case,
    lazy: &RefCell<Vec<LazyListState>>,
    wear: &RefCell<Vec<WearScalingListState>>,
    count: &Cell<Option<MutableState<usize>>>,
) -> ScrollStates {
    match case {
        Case::LazyRowsBounded => ScrollStates::Lazy(lazy.borrow().clone()),
        Case::WearScalingListScroll => ScrollStates::Wear(wear.borrow().clone()),
        Case::LayoutGrowingChildren => {
            ScrollStates::Growing(count.get().expect("the scene's child count"))
        }
        Case::SubcomposeKeptChildren | Case::SubcomposeWideChildren | Case::SubcomposeFrontRows => {
            ScrollStates::Tick(count.get().expect("the scene's tick"))
        }
        Case::MeasureSubcomposeToggle => {
            ScrollStates::MeasureToggle(Box::new(MeasureToggleDriver::new()))
        }
        Case::SubcomposeModifiers | Case::LayoutModifierChain => ScrollStates::None,
        Case::LayoutResizeAndSettle => ScrollStates::ResizeAndSettle,
        Case::LayoutQuietPasses => ScrollStates::QuietPasses,
    }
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
