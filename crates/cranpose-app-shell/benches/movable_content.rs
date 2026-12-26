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

use cranpose_app_shell::AppShell;
use cranpose_core::{
    Key, MutableState, NodeId, SlotTable, SlotsHost, location_key, remember,
    rememberMovableContentOf, rememberMutableStateOf, with_current_composer, with_key,
};
use cranpose_foundation::lazy::{LazyItems, LazyListScope, LazyListState, rememberLazyListState};
use cranpose_liquid::{LiquidContextMenu, LiquidShape, LiquidTheme, LiquidThemeSpec, SchemeMode};
use cranpose_macros::composable;
use cranpose_ui::{
    Box, BoxSpec, Color, LazyColumn, LazyColumnSpec, Modifier, Spacer, Text, TextStyle,
};

#[path = "support/front_parts.rs"]
mod front_parts;
use front_parts::FrontPartsRoot;
#[path = "support/graph_renderer.rs"]
mod graph_renderer;
use graph_renderer::GraphRenderer;
#[path = "support/ledger_alloc.rs"]
mod ledger_alloc;
#[path = "support/observer_many_states.rs"]
mod observer_many_states;
#[path = "support/recomposed_closures.rs"]
mod recomposed_closures;
use ledger_alloc::{LEDGER, LedgerRegion, PhaseCalls};
use observer_many_states::ObserverManyStatesRoot;
use recomposed_closures::{Captures, ClosuresRoot};

const DEFAULT_WARMUP: usize = 32;
const DEFAULT_FRAMES: usize = 128;
const ITEM_COUNT: usize = 2048;
const ROW_HEIGHT: f32 = 36.0;
const VIEWPORT: (u32, u32) = (360, 360);
const HEAVY_ITEM_COUNT: usize = 16_384;
const HEAVY_ROW_HEIGHT: f32 = 4.0;
const HEAVY_ROWS_PER_FRAME: f32 = 32.0;
const HEAVY_MOVABLES_PER_ROW: usize = 8;
const HEAVY_VIEWPORT: (u32, u32) = (360, 2048);
const UNORDERED_SLOTS: usize = 3;
const UNORDERED_GROUPS_PER_SLOT: usize = 32;
const UNORDERED_HALF: usize = 9;
const UNORDERED_COUNT: usize = UNORDERED_HALF * 2;
// The remembered values after the group that enters once, which the insert
// run of that group parks aside and puts back.
const PARKED_TAIL: usize = 20_000;
// Enough remembered values for the entering group to park the tail.
const ENTERING_VALUES: usize = 24;
// The step at which the group enters: inside the steady ledger's window,
// steps 61 to 120.
const ENTERING_STEP: usize = 90;
// The steps of the unordered scene that park its long tails first.
const IDLE_AFTER_STEPS: usize = 16;
// The steps of the nested short runs after those of the unordered scene: the
// thread keeps their two buffers as small spares through the idle frames.
// With the unordered steps, fewer than the steady ledger's warm-up.
const NESTED_STEPS: usize = 4;
// The remembered values after each nested entering group.
const SHORT_TAIL: usize = 200;
// The frames with no change that a counted frame of the idle case ends.
const IDLE_UPDATES: usize = 256;
// The rows of the node source cases, each recording its spacers again every
// frame.
const SOURCE_ROWS: usize = 64;
// Pages of 600 nodes opened and closed before the post-spill node-sources
// frames so the dense low index passes its spill threshold while the root lives.
const SPILL_PAGES: usize = 6;
const SPILL_PAGE_NODES: usize = 600;
// Old keyed leaves under one parent before each of which a new keyed leaf is
// prepended in the interleaved-keys case.
const INTERLEAVED_LEAVES: usize = 1024;
// Individually visited unchanged leaves following one inserted/removed empty
// group in the single-insert-kept-tail case.
const KEPT_TAIL_LEAVES: usize = 1024;
// 2,000 live nodes with one 200-node middle block removed and mounted again each commit.
const BLOCK_CHURN_HEAD: usize = 300;
const BLOCK_CHURN_MID: usize = 200;
const BLOCK_CHURN_TAIL: usize = 1_500;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BenchCase {
    LazyMovableScroll,
    LazyMovableHeavy,
    LazyContextMenuScroll,
    MovableParentFlip,
    MovableUnorderedDispose,
    ParkedRunOnce,
    IdleRecycleFrames,
    NodeSources,
    NodeSourcesWide,
    NodeSourcesAfterSpill,
    BlockChurn2k,
    InterleavedKeys,
    SingleInsertKeptTail,
    FrontPart,
    FrontEightParts,
    EqualClosures,
    ChangedClosures,
    ObserverManyStates,
}

impl BenchCase {
    const ALL: [Self; 18] = [
        Self::LazyMovableScroll,
        Self::LazyMovableHeavy,
        Self::LazyContextMenuScroll,
        Self::MovableParentFlip,
        Self::MovableUnorderedDispose,
        Self::ParkedRunOnce,
        Self::IdleRecycleFrames,
        Self::NodeSources,
        Self::NodeSourcesWide,
        Self::NodeSourcesAfterSpill,
        Self::BlockChurn2k,
        Self::InterleavedKeys,
        Self::SingleInsertKeptTail,
        Self::FrontPart,
        Self::FrontEightParts,
        Self::EqualClosures,
        Self::ChangedClosures,
        Self::ObserverManyStates,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::LazyMovableScroll => "lazy_movable_scroll",
            Self::LazyMovableHeavy => "lazy_movable_heavy",
            Self::LazyContextMenuScroll => "lazy_context_menu_scroll",
            Self::MovableParentFlip => "movable_parent_flip",
            Self::MovableUnorderedDispose => "movable_unordered_dispose",
            Self::ParkedRunOnce => "parked_run_once",
            Self::IdleRecycleFrames => "idle_recycle_frames",
            Self::NodeSources => "node_sources",
            Self::NodeSourcesWide => "node_sources_wide",
            Self::NodeSourcesAfterSpill => "node_sources_after_spill",
            Self::BlockChurn2k => "block_churn_2k",
            Self::InterleavedKeys => "interleaved_keys",
            Self::SingleInsertKeptTail => "single_insert_kept_tail",
            Self::FrontPart => "front_part",
            Self::FrontEightParts => "front_eight_parts",
            Self::EqualClosures => "equal_closures",
            Self::ChangedClosures => "changed_closures",
            Self::ObserverManyStates => "observer_many_states",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "lazy_movable_scroll" => Some(Self::LazyMovableScroll),
            "lazy_movable_heavy" => Some(Self::LazyMovableHeavy),
            "lazy_context_menu_scroll" => Some(Self::LazyContextMenuScroll),
            "movable_parent_flip" => Some(Self::MovableParentFlip),
            "movable_unordered_dispose" => Some(Self::MovableUnorderedDispose),
            "parked_run_once" => Some(Self::ParkedRunOnce),
            "idle_recycle_frames" => Some(Self::IdleRecycleFrames),
            "node_sources" => Some(Self::NodeSources),
            "node_sources_wide" => Some(Self::NodeSourcesWide),
            "node_sources_after_spill" => Some(Self::NodeSourcesAfterSpill),
            "block_churn_2k" => Some(Self::BlockChurn2k),
            "interleaved_keys" => Some(Self::InterleavedKeys),
            "single_insert_kept_tail" => Some(Self::SingleInsertKeptTail),
            "front_part" => Some(Self::FrontPart),
            "front_eight_parts" => Some(Self::FrontEightParts),
            "equal_closures" => Some(Self::EqualClosures),
            "changed_closures" => Some(Self::ChangedClosures),
            "observer_many_states" => Some(Self::ObserverManyStates),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Json,
    SteadyLedger,
}

struct Config {
    case: Option<BenchCase>,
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
            if let Some(value) = arg.strip_prefix("--case=") {
                case = Some(
                    BenchCase::parse(value)
                        .unwrap_or_else(|| panic!("unknown --case value: {value}")),
                );
            } else if let Some(value) = arg.strip_prefix("--warmup=") {
                warmup = value.parse().expect("valid --warmup");
            } else if let Some(value) = arg.strip_prefix("--frames=") {
                frames = value.parse().expect("valid --frames");
            } else if arg == "--steady-ledger" {
                output = OutputFormat::SteadyLedger;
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

enum Driver {
    Lazy {
        state: Rc<Cell<Option<LazyListState>>>,
        scroll_delta: f32,
    },
    Flip(Rc<Cell<Option<MutableState<bool>>>>),
    Step(Rc<Cell<Option<MutableState<usize>>>>),
    // The unordered scene's steps for the first IDLE_AFTER_STEPS frames, the
    // nested short runs' steps for the next NESTED_STEPS, then frames that
    // each end IDLE_UPDATES frames with no change.
    IdleAfterSteps {
        step: Rc<Cell<Option<MutableState<usize>>>>,
        nested: Rc<Cell<Option<MutableState<usize>>>>,
        steps_left: Cell<usize>,
    },
    ManyStates {
        states: Vec<MutableState<usize>>,
        next: Cell<usize>,
    },
}

impl Driver {
    fn step<const WARMUP: bool>(&self, shell: &mut AppShell<GraphRenderer>) {
        match self {
            Self::Lazy {
                state: handle,
                scroll_delta,
            } => {
                let state = handle.get().expect("lazy list state captured");
                let consumed = shell
                    .app_context()
                    .enter(|| state.dispatch_scroll_delta(*scroll_delta));
                assert!(consumed.abs() > 0.0, "lazy scroll frame must advance");
                update_shell::<WARMUP>(shell);
                while shell.run_idle_prefetch(None, |_| false) {}
            }
            Self::Flip(handle) => {
                let side = handle.get().expect("flip state captured");
                shell.app_context().enter(|| side.set(!side.get()));
                update_shell::<WARMUP>(shell);
            }
            Self::Step(handle) => step_once::<WARMUP>(shell, handle),
            Self::IdleAfterSteps {
                step,
                nested,
                steps_left,
            } => match steps_left.get() {
                0 => {
                    for _ in 0..IDLE_UPDATES {
                        update_shell::<WARMUP>(shell);
                    }
                }
                left => {
                    steps_left.set(left - 1);
                    step_once::<WARMUP>(shell, if left > NESTED_STEPS { step } else { nested });
                }
            },
            Self::ManyStates { states, next } => {
                let value = next.get() + 1;
                next.set(value);
                shell.app_context().enter(|| {
                    let snapshot = cranpose_core::snapshot_v2::take_mutable_snapshot(None, None);
                    snapshot.enter(|| {
                        for state in states {
                            state.set(value);
                        }
                    });
                    snapshot.apply().check();
                });
                update_shell::<WARMUP>(shell);
            }
        }
    }
}

fn step_once<const WARMUP: bool>(shell: &mut AppShell<GraphRenderer>, handle: &StepHandle) {
    let step = handle.get().expect("step state captured");
    shell.app_context().enter(|| step.set(step.get() + 1));
    update_shell::<WARMUP>(shell);
}

#[composable]
fn MovableRowBody(index: usize) {
    let content = rememberMovableContentOf(move || {
        Box(
            Modifier::empty()
                .fill_max_width()
                .height(ROW_HEIGHT)
                .background(Color((index % 7) as f32 / 7.0, 0.35, 0.75, 1.0)),
            BoxSpec::default(),
            move || {
                Text(
                    format!("Movable row {index}"),
                    Modifier::empty(),
                    TextStyle::default(),
                );
            },
        );
    });
    Box(
        Modifier::empty().fill_max_width().height(ROW_HEIGHT),
        BoxSpec::default(),
        move || content.show(),
    );
}

#[composable]
fn HeavyMovableRowBody(index: usize) {
    Box(
        Modifier::empty().fill_max_width().height(HEAVY_ROW_HEIGHT),
        BoxSpec::default(),
        move || {
            for slot in 0..HEAVY_MOVABLES_PER_ROW {
                with_key(&slot, || {
                    let content = rememberMovableContentOf(move || {
                        Box(
                            Modifier::empty()
                                .size_points(40.0, HEAVY_ROW_HEIGHT)
                                .background(Color(
                                    ((index + slot) % 7) as f32 / 7.0,
                                    0.35,
                                    0.75,
                                    1.0,
                                )),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                    Box(
                        Modifier::empty().size_points(40.0, HEAVY_ROW_HEIGHT),
                        BoxSpec::default(),
                        move || content.show(),
                    );
                });
            }
        },
    );
}

#[composable]
fn ContextMenuRowBody(index: usize) {
    LiquidContextMenu(
        Modifier::empty().fill_max_width().height(ROW_HEIGHT),
        LiquidShape::RoundedRect(10.0),
        "Actions",
        |_| {},
        move || {
            Text(
                format!("Menu row {index}"),
                Modifier::empty().fill_max_width().height(ROW_HEIGHT),
                TextStyle::default(),
            );
        },
    );
}

#[composable]
fn LazyMovableList(handle: Rc<Cell<Option<LazyListState>>>, case: BenchCase) {
    let list = rememberLazyListState();
    handle.set(Some(list));
    let item_count = match case {
        BenchCase::LazyMovableHeavy => HEAVY_ITEM_COUNT,
        BenchCase::LazyMovableScroll | BenchCase::LazyContextMenuScroll => ITEM_COUNT,
        _ => unreachable!("non-lazy case uses its own root"),
    };
    LazyColumn(
        Modifier::empty().fill_max_size(),
        list,
        LazyColumnSpec::default(),
        move |scope| {
            scope.items(
                LazyItems::new(item_count).key(|index| index as u64),
                move |index| {
                    with_key(&(index as u64), || match case {
                        BenchCase::LazyMovableScroll => MovableRowBody(index),
                        BenchCase::LazyMovableHeavy => HeavyMovableRowBody(index),
                        BenchCase::LazyContextMenuScroll => ContextMenuRowBody(index),
                        _ => unreachable!("non-lazy case uses its own root"),
                    });
                },
            );
        },
    );
}

#[composable]
fn UnorderedMovableGroup(group: usize, phase: usize) {
    if phase == 0 {
        return;
    }
    // Phase 1 composes the second half first; phase 2 prepends the first half
    // so phase 0 disposes one leaving group whose sole-owned movables sit in
    // non-rising id order past the inline capacity.
    let start = if phase == 1 { UNORDERED_HALF } else { 0 };
    let container_key = location_key(file!(), line!(), column!());
    with_current_composer(|composer| {
        composer.with_group(container_key, |_| {
            for index in start..UNORDERED_COUNT {
                with_key(&index, || {
                    let content = rememberMovableContentOf(move || {
                        let _payload = remember(|| group.wrapping_add(index));
                    });
                    content.show();
                });
            }
        });
    });
}

#[composable]
fn MovableUnorderedRoot(handle: Rc<Cell<Option<MutableState<usize>>>>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    let current = step.get();
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            for slot in 0..UNORDERED_SLOTS {
                let phase = (current + slot) % UNORDERED_SLOTS;
                with_key(&slot, || {
                    for group in 0..UNORDERED_GROUPS_PER_SLOT {
                        with_key(&group, || UnorderedMovableGroup(group, phase));
                    }
                });
            }
        },
    );
}

// One remembered value in a group of its own.
#[composable]
fn RememberedValue(index: usize) {
    let _value = remember(|| index);
}

// `PARKED_TAIL` remembered values, which never change.
#[composable]
fn ParkedTail() {
    for index in 0..PARKED_TAIL {
        with_key(&index, || RememberedValue(index));
    }
}

// `ENTERING_VALUES` remembered values.
#[composable]
fn EnteringValues() {
    for index in 0..ENTERING_VALUES {
        with_key(&index, || RememberedValue(index));
    }
}

// `SHORT_TAIL` remembered values, which never change.
#[composable]
fn ShortTail() {
    for index in 0..SHORT_TAIL {
        with_key(&index, || RememberedValue(index));
    }
}

// A group under a new key each step before `SHORT_TAIL` values, whose body
// composes a separate slot table, where a group under the same key enters
// before `SHORT_TAIL` values too: the two runs park their tails at once, in
// two buffers that the thread then keeps as small spares.
#[composable]
fn NestedShortRuns(handle: Rc<Cell<Option<MutableState<usize>>>>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    let host = remember(|| Rc::new(SlotsHost::new(SlotTable::new()))).with(Rc::clone);
    let current = step.get();
    with_key(&current, || {
        EnteringValues();
        with_current_composer(|composer| {
            composer
                .subcompose_in(&host, None, |_| {
                    with_key(&current, || EnteringValues());
                    ShortTail();
                })
                .expect("nested slot table composes");
        });
    });
    ShortTail();
}

// A group of values that enters before the tail at `ENTERING_STEP` and stays:
// that step's insert run parks the long tail once, and no step after it parks
// anything.
#[composable]
fn ParkedRunRoot(handle: Rc<Cell<Option<MutableState<usize>>>>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    if step.get() >= ENTERING_STEP {
        with_key(&"entering", || {
            for index in 0..ENTERING_VALUES {
                with_key(&index, || RememberedValue(index));
            }
        });
    }
    ParkedTail();
}

#[composable]
fn MovableFlipRoot(handle: Rc<Cell<Option<MutableState<bool>>>>) {
    let side = rememberMutableStateOf(|| true);
    handle.set(Some(side));
    let content = rememberMovableContentOf(|| {
        Box(
            Modifier::empty()
                .size_points(140.0, 80.0)
                .background(Color(0.25, 0.55, 0.85, 1.0)),
            BoxSpec::default(),
            || {
                Box(
                    Modifier::empty().size_points(80.0, 40.0),
                    BoxSpec::default(),
                    || {
                        Text("Movable payload", Modifier::empty(), TextStyle::default());
                    },
                );
            },
        );
    });
    let in_left = side.get();
    let left_content = content.clone();
    Box(
        Modifier::empty().size_points(180.0, 180.0),
        BoxSpec::default(),
        move || {
            if in_left {
                left_content.show();
            }
        },
    );
    Box(
        Modifier::empty().size_points(180.0, 180.0),
        BoxSpec::default(),
        move || {
            if !in_left {
                content.show();
            }
        },
    );
}

// Twelve spacers: the composable macro keys each `let` statement by a branch
// guard of its own, so each spacer is a node source of its own, in the
// caller's group, under the caller's statement.
#[composable(no_skip)]
fn TwelveSources() -> [NodeId; 12] {
    let s0 = Spacer(Modifier::empty());
    let s1 = Spacer(Modifier::empty());
    let s2 = Spacer(Modifier::empty());
    let s3 = Spacer(Modifier::empty());
    let s4 = Spacer(Modifier::empty());
    let s5 = Spacer(Modifier::empty());
    let s6 = Spacer(Modifier::empty());
    let s7 = Spacer(Modifier::empty());
    let s8 = Spacer(Modifier::empty());
    let s9 = Spacer(Modifier::empty());
    let s10 = Spacer(Modifier::empty());
    let s11 = Spacer(Modifier::empty());
    [s0, s1, s2, s3, s4, s5, s6, s7, s8, s9, s10, s11]
}

// A row that records its nodes again whenever the step changes: twelve node
// sources, or four times twelve with `wide`. Among twelve sources, some two
// fall into one of 32 slots for nearly every set of keys; forty-eight sources
// always share slots, wherever the lines of this file put their keys.
#[composable]
fn SourceRow(step: MutableState<usize>, wide: bool) {
    black_box(step.get());
    let near = TwelveSources();
    black_box(near);
    if wide {
        let first = TwelveSources();
        let second = TwelveSources();
        let third = TwelveSources();
        black_box([first, second, third]);
    }
}

#[composable]
fn SourceRowsRoot(handle: Rc<Cell<Option<MutableState<usize>>>>, wide: bool) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            for row in 0..SOURCE_ROWS {
                with_key(&row, || SourceRow(step, wide));
            }
        },
    );
}

#[composable]
fn ChurnPage(nodes: usize) {
    for _ in 0..nodes {
        let spacer = Spacer(Modifier::empty());
        black_box(spacer);
    }
}

// Keeps the root live while opening `SPILL_PAGES` pages of `SPILL_PAGE_NODES`
// spacers, mounts `SourceRow`s above those ids, then closes the churn pages so
// compaction drops below a quarter occupancy before steady `node-sources` runs.
#[composable]
fn SourceRowsAfterSpillRoot(
    step_handle: Rc<Cell<Option<MutableState<usize>>>>,
    phase_handle: Rc<Cell<Option<MutableState<usize>>>>,
) {
    let phase = rememberMutableStateOf(|| 0usize);
    let step = rememberMutableStateOf(|| 0usize);
    phase_handle.set(Some(phase));
    step_handle.set(Some(step));
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            let current_phase = phase.get();
            if current_phase <= SPILL_PAGES {
                let open_pages = (current_phase + 1).min(SPILL_PAGES);
                for page in 0..open_pages {
                    with_key(&("churn", page), || ChurnPage(SPILL_PAGE_NODES));
                }
            }
            if current_phase >= SPILL_PAGES {
                with_key(&"sources", || {
                    Box(
                        Modifier::empty().fill_max_size(),
                        BoxSpec::default(),
                        move || {
                            for row in 0..SOURCE_ROWS {
                                with_key(&row, || SourceRow(step, false));
                            }
                        },
                    );
                });
            }
        },
    );
}

#[composable]
fn BlockChurnMid(step: MutableState<usize>) {
    if step.get().is_multiple_of(2) {
        ChurnPage(BLOCK_CHURN_MID);
    }
}

// Holds 2,000 live nodes while each commit removes or remounts the 200-node
// middle block, proving partial block churn does not rehouse kept nodes.
#[composable]
fn BlockChurn2kRoot(handle: Rc<Cell<Option<MutableState<usize>>>>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    Box(
        Modifier::empty().fill_max_size(),
        BoxSpec::default(),
        move || {
            with_key(&"head", || {
                Box(Modifier::empty(), BoxSpec::default(), || {
                    ChurnPage(BLOCK_CHURN_HEAD);
                });
            });
            with_key(&"mid", || {
                Box(Modifier::empty(), BoxSpec::default(), move || {
                    BlockChurnMid(step);
                });
            });
            with_key(&"tail", || {
                Box(Modifier::empty(), BoxSpec::default(), || {
                    ChurnPage(BLOCK_CHURN_TAIL);
                });
            });
        },
    );
}

// Cycles 0 (empty) -> 1 (1,024 old keyed leaves) -> 2 (a new keyed leaf
// prepended before each old leaf under the same parent) -> 0.
#[composable]
fn InterleavedKeysRoot(handle: Rc<Cell<Option<MutableState<usize>>>>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    let phase = step.get() % 3;
    if phase == 0 {
        return;
    }
    let prepend = phase == 2;
    with_key(&"interleaved-parent", || {
        for index in 0..INTERLEAVED_LEAVES {
            if prepend {
                with_key(&("new", index), || {});
            }
            with_key(&("old", index), || {});
        }
    });
}

// Alternates inserting and removing one empty keyed group inside a leading
// slot ahead of 1,024 individually visited unchanged keyed leaves.
#[composable]
fn SingleInsertKeptTailRoot(handle: Rc<Cell<Option<MutableState<usize>>>>) {
    let step = rememberMutableStateOf(|| 0usize);
    handle.set(Some(step));
    let insert = step.get() % 2 == 1;
    with_key(&"front-slot", || {
        if insert {
            with_key(&"single-new", || {});
        }
    });
    for index in 0..KEPT_TAIL_LEAVES {
        with_key(&index, || {});
    }
}

#[inline(never)]
fn start_shell(case: BenchCase) -> (AppShell<GraphRenderer>, Driver) {
    let (width, height) = if case == BenchCase::LazyMovableHeavy {
        HEAVY_VIEWPORT
    } else {
        VIEWPORT
    };
    let key = location_key(file!(), line!(), column!());
    match case {
        BenchCase::LazyMovableScroll | BenchCase::LazyMovableHeavy => {
            cranpose_ui::set_idle_prefetch_passes(true);
            let handle = Rc::new(Cell::new(None));
            let captured = Rc::clone(&handle);
            let mut shell = AppShell::new_with_size(
                GraphRenderer::default(),
                key,
                move || LazyMovableList(Rc::clone(&captured), case),
                (width, height),
                (width as f32, height as f32),
            );
            shell.update();
            while shell.run_idle_prefetch(None, |_| false) {}
            let scroll_delta = match case {
                BenchCase::LazyMovableHeavy => -(HEAVY_ROW_HEIGHT * HEAVY_ROWS_PER_FRAME),
                _ => -ROW_HEIGHT,
            };
            (
                shell,
                Driver::Lazy {
                    state: handle,
                    scroll_delta,
                },
            )
        }
        BenchCase::LazyContextMenuScroll => {
            cranpose_ui::set_idle_prefetch_passes(true);
            let handle = Rc::new(Cell::new(None));
            let captured = Rc::clone(&handle);
            let mut shell = AppShell::new_with_size(
                GraphRenderer::default(),
                key,
                move || {
                    let captured = Rc::clone(&captured);
                    LiquidTheme(LiquidThemeSpec::system(SchemeMode::Light), move || {
                        LazyMovableList(Rc::clone(&captured), BenchCase::LazyContextMenuScroll);
                    });
                },
                (width, height),
                (width as f32, height as f32),
            );
            shell.update();
            while shell.run_idle_prefetch(None, |_| false) {}
            (
                shell,
                Driver::Lazy {
                    state: handle,
                    scroll_delta: -ROW_HEIGHT,
                },
            )
        }
        BenchCase::MovableParentFlip => {
            cranpose_ui::set_idle_prefetch_passes(false);
            let handle = Rc::new(Cell::new(None));
            let captured = Rc::clone(&handle);
            let mut shell = AppShell::new_with_size(
                GraphRenderer::default(),
                key,
                move || MovableFlipRoot(Rc::clone(&captured)),
                (width, height),
                (width as f32, height as f32),
            );
            shell.update();
            (shell, Driver::Flip(handle))
        }
        BenchCase::MovableUnorderedDispose
        | BenchCase::ParkedRunOnce
        | BenchCase::IdleRecycleFrames
        | BenchCase::NodeSources
        | BenchCase::NodeSourcesWide
        | BenchCase::NodeSourcesAfterSpill
        | BenchCase::BlockChurn2k
        | BenchCase::InterleavedKeys
        | BenchCase::SingleInsertKeptTail
        | BenchCase::FrontPart
        | BenchCase::FrontEightParts
        | BenchCase::EqualClosures
        | BenchCase::ChangedClosures => start_stepped_shell(case, key, (width, height)),
        BenchCase::ObserverManyStates => start_many_states_shell(key, (width, height)),
    }
}

fn start_many_states_shell(
    key: Key,
    (width, height): (u32, u32),
) -> (AppShell<GraphRenderer>, Driver) {
    cranpose_ui::set_idle_prefetch_passes(false);
    let states_handle: Rc<RefCell<Vec<MutableState<usize>>>> = Rc::new(RefCell::new(Vec::new()));
    let captured = Rc::clone(&states_handle);
    let mut shell = AppShell::new_with_size(
        GraphRenderer::default(),
        key,
        move || ObserverManyStatesRoot(Rc::clone(&captured)),
        (width, height),
        (width as f32, height as f32),
    );
    shell.update();
    let states = std::mem::take(&mut *states_handle.borrow_mut());
    assert_eq!(
        states.len(),
        1_000,
        "observer_many_states captures 1,000 states"
    );
    assert!(
        states
            .iter()
            .all(|state| state.as_state().has_subscribers()),
        "every state in observer_many_states is observed by the draw observer",
    );
    (
        shell,
        Driver::ManyStates {
            states,
            next: Cell::new(0),
        },
    )
}

// The shell of a case whose frames step a state of its root: the unordered
// scene, the run parked once, the idle frames after both kinds of runs and
// the node source rows.
fn start_stepped_shell(
    case: BenchCase,
    key: Key,
    (width, height): (u32, u32),
) -> (AppShell<GraphRenderer>, Driver) {
    cranpose_ui::set_idle_prefetch_passes(false);
    let handle = Rc::new(Cell::new(None));
    let captured = Rc::clone(&handle);
    let nested = Rc::new(Cell::new(None));
    let nested_captured = Rc::clone(&nested);
    let mut shell = AppShell::new_with_size(
        GraphRenderer::default(),
        key,
        move || match case {
            BenchCase::ParkedRunOnce => ParkedRunRoot(Rc::clone(&captured)),
            BenchCase::IdleRecycleFrames => {
                MovableUnorderedRoot(Rc::clone(&captured));
                NestedShortRuns(Rc::clone(&nested_captured));
            }
            BenchCase::NodeSources => SourceRowsRoot(Rc::clone(&captured), false),
            BenchCase::NodeSourcesWide => SourceRowsRoot(Rc::clone(&captured), true),
            BenchCase::NodeSourcesAfterSpill => {
                SourceRowsAfterSpillRoot(Rc::clone(&captured), Rc::clone(&nested_captured));
            }
            BenchCase::BlockChurn2k => BlockChurn2kRoot(Rc::clone(&captured)),
            BenchCase::InterleavedKeys => InterleavedKeysRoot(Rc::clone(&captured)),
            BenchCase::SingleInsertKeptTail => SingleInsertKeptTailRoot(Rc::clone(&captured)),
            BenchCase::FrontPart => FrontPartsRoot(Rc::clone(&captured), 1),
            BenchCase::FrontEightParts => FrontPartsRoot(Rc::clone(&captured), 8),
            BenchCase::EqualClosures => ClosuresRoot(Rc::clone(&captured), Captures::Equal),
            BenchCase::ChangedClosures => ClosuresRoot(Rc::clone(&captured), Captures::Changed),
            _ => MovableUnorderedRoot(Rc::clone(&captured)),
        },
        (width, height),
        (width as f32, height as f32),
    );
    shell.update();
    if case == BenchCase::NodeSourcesAfterSpill {
        for next_phase in 1..=(SPILL_PAGES + 1) {
            let phase = nested.get().expect("spill phase state captured");
            shell.app_context().enter(|| phase.set(next_phase));
            shell.update_after_frame_interval(WARMUP_FRAME_INTERVAL);
        }
        // Let the recycle pool trim and compact the churned ids before warmup.
        for _ in 0..4 {
            shell.update_after_frame_interval(WARMUP_FRAME_INTERVAL);
        }
    }
    let driver = if case == BenchCase::IdleRecycleFrames {
        Driver::IdleAfterSteps {
            step: handle,
            nested,
            steps_left: Cell::new(IDLE_AFTER_STEPS + NESTED_STEPS),
        }
    } else {
        Driver::Step(handle)
    };
    (shell, driver)
}

type StepHandle = Cell<Option<MutableState<usize>>>;

// Past AppShell's 500 ms rest-before-trim window so warm-up quiet updates
// always finish resting before counted frames start, regardless of wall time.
const WARMUP_FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

#[inline]
fn update_shell<const WARMUP: bool>(shell: &mut AppShell<GraphRenderer>) {
    if WARMUP {
        shell.update_after_frame_interval(WARMUP_FRAME_INTERVAL);
    } else {
        shell.update();
    }
}

#[inline(never)]
fn steady_frames(shell: &mut AppShell<GraphRenderer>, driver: &Driver, frames: usize) {
    for _ in 0..frames {
        driver.step::<false>(shell);
    }
}

fn run_case(case: BenchCase, config: &Config) {
    let start_region = LedgerRegion::new();
    let (mut shell, driver) = start_shell(case);
    let PhaseCalls {
        stats: started,
        realloc_kept: start_kept,
    } = start_region.change();

    for _ in 0..config.warmup {
        driver.step::<true>(&mut shell);
    }

    let steady_region = LedgerRegion::new();
    let started_at = Instant::now();
    steady_frames(&mut shell, &driver, config.frames);
    let elapsed = started_at.elapsed().as_nanos();
    let PhaseCalls {
        stats: steady,
        realloc_kept: steady_kept,
    } = steady_region.change();
    black_box(&mut shell);

    match config.output {
        OutputFormat::SteadyLedger => {
            std::mem::forget(shell);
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
            let frames_u128 = config.frames.max(1) as u128;
            println!(
                "{{\"benchmark\":\"movable_content\",\"phase\":\"{}\",\"warmup_frames\":{},\"frames\":{},\"allocations\":{},\"reallocations\":{},\"deallocations\":{},\"bytes_allocated\":{},\"bytes_deallocated\":{},\"elapsed_ns\":{elapsed},\"ns_per_frame\":{}}}",
                case.name(),
                config.warmup,
                config.frames,
                steady.allocations,
                steady.reallocations,
                steady.deallocations,
                steady.bytes_allocated,
                steady.bytes_deallocated,
                elapsed / frames_u128,
            );
        }
    }
}

fn main() {
    let config = Config::from_args();
    match config.case {
        Some(case) => run_case(case, &config),
        None => {
            for case in BenchCase::ALL {
                run_case(case, &config);
            }
        }
    }
}
