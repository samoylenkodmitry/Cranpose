#![allow(clippy::print_stdout, reason = "a test prints what it measured")]

use std::{
    alloc::System,
    cell::{Cell, RefCell},
    fmt::Write as _,
    rc::Rc,
};

use cranpose_core::{MemoryApplier, MutableState, NodeId, rememberMutableStateOf};
use cranpose_foundation::lazy::{LazyListScope, LazyListState, rememberLazyListState};
use cranpose_render_common::{
    NodeUpdate,
    graph::{HitTestNode, ProjectiveTransform},
    graph_scene::{HitGeometry, Scene},
    hit_graph::{HitGraphSink, collect_hits_from_graph},
    scene_store::{ItemRef, LayerRef},
};
use cranpose_ui::{
    Brush, Color, CornerRadii, GraphicsLayer, LayoutEngine, LayoutNode, LazyColumn, LazyColumnSpec,
    MeasureLayoutOptions, Modifier, Size, Text, TextStyle, measure_layout_with_options,
    widgets::{Box, BoxSpec, Column, ColumnSpec},
};
use cranpose_ui_graphics::{CommandRecording, DrawScope, Rect};
use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[macro_use]
#[path = "../../../../coroflow/tests/support/main_thread_test.rs"]
mod main_thread_test;
mod font_files;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const PASSES: usize = 10;

// The layout an app runs each frame while no screen reader is connected.
const FRAME_LAYOUT: MeasureLayoutOptions = MeasureLayoutOptions {
    collect_semantics: false,
    build_layout_tree: false,
};

// The ids of the records directly under the root of `graph`, the cells
// of the column.
fn cell_ids(graph: &Scene) -> Vec<NodeId> {
    graph
        .root_layer()
        .into_iter()
        .flat_map(LayerRef::children)
        .filter_map(LayerRef::owner)
        .collect()
}

/// Allocations per pass of `pass` over the graph of a column of `cells`
/// tilted, filled and labelled cells, like the cells of the grid benchmark.
fn allocations_per_pass(
    cells: usize,
    mut pass: impl FnMut(&mut MemoryApplier, NodeId, &mut Scene),
) -> usize {
    let composition = cranpose_ui::run_test_composition(move || {
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            for index in 0..cells {
                Box(
                    Modifier::empty()
                        .size(Size::new(40.0, 12.0))
                        .padding(1.0)
                        .graphics_layer_value(GraphicsLayer {
                            rotation_z: 2.0,
                            ..Default::default()
                        })
                        .background(Color::RED)
                        .rounded_corners(3.0),
                    BoxSpec::default(),
                    move || {
                        Text(
                            format!("cell {index}"),
                            Modifier::empty(),
                            TextStyle::default(),
                        );
                    },
                );
            }
        });
    });
    let root = composition.root().expect("a composed root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    applier
        .compute_layout(root, Size::new(400.0, 4000.0))
        .expect("layout");
    let mut graph = Scene::new();
    graph.rebuild_from_applier(&mut applier.borrow(), root);
    assert!(graph.root_layer().is_some(), "render graph");
    assert_eq!(cell_ids(&graph).len(), cells, "every cell is a layer");
    pass(&mut applier.borrow(), root, &mut graph);
    pass(&mut applier.borrow(), root, &mut graph);
    let region = Region::new(GLOBAL);
    for _ in 0..PASSES {
        pass(&mut applier.borrow(), root, &mut graph);
    }
    let allocations = region.change().allocations;
    applier.borrow().clear_runtime_handle();
    allocations / PASSES
}

/// Allocations per cell of `pass`, past what a pass costs whatever the
/// number of cells.
fn allocations_per_cell(mut pass: impl FnMut(&mut MemoryApplier, NodeId, &mut Scene)) -> f64 {
    let few = allocations_per_pass(10, &mut pass);
    let many = allocations_per_pass(110, &mut pass);
    (many - few) as f64 / 100.0
}

/// Rebuilding a layer takes the allocations of the layer it replaces, so a
/// cell rebuilt with the same content allocates nothing of its own.
fn rebuilding_a_cell_reuses_the_cell_it_replaces() {
    let per_cell = allocations_per_cell(|applier, root, graph| {
        let dirty: Vec<_> = cell_ids(graph)
            .into_iter()
            .map(|id| (id, NodeUpdate::Content))
            .collect();
        assert!(
            graph.update_from_applier(applier, root, &dirty),
            "the cells rebuild in place"
        );
    });
    println!("allocations per rebuilt cell: {per_cell}");
    assert!(per_cell <= 0.5, "{per_cell} allocations per rebuilt cell");
}

/// Rebuilding the whole graph takes the allocations of the graph it
/// replaces.
fn rebuilding_the_graph_reuses_the_graph_it_replaces() {
    let per_cell = allocations_per_cell(|applier, root, graph| {
        graph.rebuild_from_applier(applier, root);
    });
    println!("allocations per cell of a rebuilt graph: {per_cell}");
    assert!(
        per_cell <= 0.5,
        "{per_cell} allocations per cell of a rebuilt graph"
    );
}

/// A scene update keeps the map of its dirty nodes from the update before:
/// updating one cell allocates what the cell's rebuild allocates alone.
fn updating_one_cell_reuses_the_dirty_node_map() {
    let allocations = allocations_per_pass(10, |applier, root, graph| {
        let dirty = [(cell_ids(graph)[0], NodeUpdate::Content)];
        assert!(
            graph.update_from_applier(applier, root, &dirty),
            "the cell rebuilds in place"
        );
    });
    println!("allocations per one-cell update: {allocations}");
    assert!(
        allocations <= 2,
        "{allocations} allocations per one-cell update"
    );
}

const ROW_HEIGHT: f32 = 40.0;

/// Allocations of each scene update that scrolls a lazy column of filled,
/// labelled rows by one row, the scroll and its layout left out.
fn scroll_step_allocations() -> usize {
    let state_holder: Rc<RefCell<Option<LazyListState>>> = Rc::default();
    let holder = Rc::clone(&state_holder);
    let composition = cranpose_ui::run_test_composition(move || {
        let list_state = rememberLazyListState();
        *holder.borrow_mut() = Some(list_state);
        LazyColumn(
            Modifier::empty().size(Size::new(240.0, 320.0)),
            list_state,
            LazyColumnSpec::default(),
            |scope| {
                scope.items(400, |index| {
                    Box(
                        Modifier::empty()
                            .size(Size::new(240.0, ROW_HEIGHT))
                            .background(Color::RED)
                            .rounded_corners(3.0),
                        BoxSpec::default(),
                        move || {
                            Text(
                                format!("row {index}"),
                                Modifier::empty(),
                                TextStyle::default(),
                            );
                        },
                    );
                });
            },
        );
    });
    let root = composition.root().expect("a composed root");
    let viewport = Size::new(240.0, 320.0);
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    applier.compute_layout(root, viewport).expect("layout");
    let mut graph = Scene::new();
    graph.rebuild_from_applier(&mut applier.borrow(), root);
    assert!(graph.root_layer().is_some(), "render graph");
    let _ = applier
        .borrow()
        .take_structural_change_parents_attached_to(root);
    applier.borrow().clear_runtime_handle();
    drop(applier);
    let list_state = (*state_holder.borrow()).expect("the list state");
    let mut step = || {
        assert_ne!(list_state.dispatch_scroll_delta(-ROW_HEIGHT), 0.0);
        let mut dirty = cranpose_ui::pending_layout_repass_nodes_snapshot();
        dirty.extend(cranpose_ui::pending_measure_repass_nodes_snapshot());
        let handle = composition.runtime_handle();
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(handle);
        applier.compute_layout(root, viewport).expect("layout");
        dirty.extend(
            applier
                .borrow()
                .take_structural_change_parents_attached_to(root),
        );
        dirty.sort_unstable();
        dirty.dedup();
        let updates: Vec<_> = dirty.iter().map(|&id| (id, NodeUpdate::Content)).collect();
        let region = Region::new(GLOBAL);
        assert!(
            graph.update_from_applier(&mut applier.borrow(), root, &updates),
            "the scroll updates the scene in place"
        );
        let allocations = region.change().allocations;
        applier.borrow().clear_runtime_handle();
        allocations
    };
    for _ in 0..3 {
        step();
    }
    (0..PASSES).map(|_| step()).sum::<usize>() / PASSES
}

/// A row scrolling in takes the allocations of the row that scrolled out:
/// what it allocates is its own draw recording.
fn a_row_scrolling_in_reuses_the_row_that_scrolled_out() {
    let allocations = scroll_step_allocations();
    println!("allocations per one-row scroll step: {allocations}");
    assert!(
        allocations <= 6,
        "{allocations} allocations per scroll step"
    );
}

// What the texts of a ticker show each frame.
#[derive(Clone, Copy, Debug)]
enum TickerText {
    // One of four words, as a ticker's texts do.
    Words,
    // A new number the app formats, as a counter's text does: numbers of
    // five digits, as a counter shows between the steps that lengthen it.
    Numbers,
    // A number of three to six digits, one digit longer or shorter than the
    // last, as a price that gains or loses a digit.
    Digits,
    // The frame's number, which each text reads from the state it is given.
    State,
}

// Allocations a frame of `texts` texts that all change each frame, showing
// `shown`.
fn ticker_frame_allocations(texts: usize, shown: TickerText) -> usize {
    // The values a text shows in turn.
    const CYCLE: usize = 4;
    const WORDS: [&str; CYCLE] = ["alpha", "bravo", "charlie", "delta"];
    const DIGITS: [usize; CYCLE] = [100, 1_000, 10_000, 100_000];
    // A value shows first in the first cycle and comes back in the second,
    // when the shared cache keeps it; the frame after, the text replaces the
    // string the cache keeps. The counted frames start after those.
    const WARM_UP: usize = 2 * CYCLE + 1;
    let texts = move |tick: MutableState<usize>| {
        for index in 0..texts {
            let style = TextStyle::default();
            match shown {
                TickerText::Words => Text(
                    WORDS[(tick.get() + index) % WORDS.len()],
                    Modifier::empty(),
                    style,
                ),
                TickerText::Numbers => Text(
                    format!("{}", 10_000 + tick.get() * 1000 + index),
                    Modifier::empty(),
                    style,
                ),
                TickerText::Digits => Text(
                    format!("{}", DIGITS[(tick.get() + index) % DIGITS.len()] + index),
                    Modifier::empty(),
                    style,
                ),
                TickerText::State => Text(tick, Modifier::empty(), style),
            };
        }
    };
    changing_frames(texts, WARM_UP, PASSES).allocations / PASSES
}

// What `counted` frames of a column of `texts` allocate, after `warm_up`,
// each frame showing the texts of the next tick, which `texts` reads from
// the state it is given. A frame is composition, the layout an app runs
// while no screen reader is connected and the scene update together.
fn changing_frames(
    texts: impl Fn(MutableState<usize>) + Copy + 'static,
    warm_up: usize,
    counted: usize,
) -> stats_alloc::Stats {
    let tick_holder: Rc<RefCell<Option<MutableState<usize>>>> = Rc::default();
    let holder = Rc::clone(&tick_holder);
    let mut composition = cranpose_ui::run_test_composition(move || {
        let tick = rememberMutableStateOf(|| 0usize);
        *holder.borrow_mut() = Some(tick);
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            texts(tick);
        });
    });
    let root = composition.root().expect("a composed root");
    let viewport = Size::new(400.0, 4000.0);
    let tick = (*tick_holder.borrow()).expect("the tick state");
    let mut graph = Scene::new();
    let mut updates = Vec::new();
    let mut frame = |count: usize| {
        tick.set(count);
        composition
            .process_invalid_scopes()
            .expect("the texts recompose");
        let handle = composition.runtime_handle();
        let applier = composition.applier_handle();
        applier.borrow().set_runtime_handle(handle);
        measure_layout_with_options(&applier, root, viewport, FRAME_LAYOUT).expect("layout");
        if graph.root_layer().is_none() {
            graph.rebuild_from_applier(&mut applier.borrow(), root);
        }
        updates.clear();
        applier
            .borrow()
            .with_node::<LayoutNode, _>(root, |column| {
                let children = column.children().iter();
                updates.extend(children.map(|id| (id, NodeUpdate::Content)));
            })
            .expect("the column");
        assert!(
            graph.update_from_applier(&mut applier.borrow(), root, &updates),
            "the scene takes the update in place"
        );
        applier.borrow().clear_runtime_handle();
    };
    for count in 1..=warm_up {
        frame(count);
    }
    let region = Region::new(GLOBAL);
    for count in warm_up + 1..=warm_up + counted {
        frame(count);
    }
    region.change()
}

// A fixed text that shows another string each frame takes the room of a
// string and a layout it gave up before: it allocates nothing of its own.
// A counter's text allocates the string the app formats, one whose digits
// grow and shrink too, and a text of a state the string of the state's
// value.
fn a_text_changing_each_frame_reuses_its_string_and_layout() {
    for (shown, own) in [
        (TickerText::Words, 0.0),
        (TickerText::Numbers, 1.0),
        (TickerText::Digits, 1.0),
        (TickerText::State, 1.0),
    ] {
        let few = ticker_frame_allocations(10, shown);
        let many = ticker_frame_allocations(110, shown);
        let per_text = many.saturating_sub(few) as f64 / 100.0;
        println!("allocations per changing text a frame, {shown:?}: {per_text}");
        assert!(
            per_text <= own + 0.1,
            "{per_text} allocations per changing text a frame, {shown:?}"
        );
    }
}

// The allocations of a first frame of `texts` texts, each a number the app
// formats from `first` up: composition, the layout an app runs while no
// screen reader is connected and the scene built.
fn first_frame_allocations(texts: usize, first: usize) -> usize {
    let region = Region::new(GLOBAL);
    let composition = cranpose_ui::run_test_composition(move || {
        Column(Modifier::empty(), ColumnSpec::default(), move || {
            for index in 0..texts {
                Text(
                    format!("{}", first + index),
                    Modifier::empty(),
                    TextStyle::default(),
                );
            }
        });
    });
    let root = composition.root().expect("a composed root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    let viewport = Size::new(400.0, 4000.0);
    measure_layout_with_options(&applier, root, viewport, FRAME_LAYOUT).expect("layout");
    Scene::new().rebuild_from_applier(&mut applier.borrow(), root);
    applier.borrow().clear_runtime_handle();
    region.change().allocations
}

// A new text allocates its node, its modifier, its string and its layout,
// besides the string the app formats.
fn a_new_text_allocates_within_its_budget() {
    let few = first_frame_allocations(10, 20_000);
    let many = first_frame_allocations(110, 30_000);
    let per_text = many.saturating_sub(few) as f64 / 100.0;
    println!("allocations per new text: {per_text}");
    assert!(per_text <= 15.15, "{per_text} allocations per new text");
}

// A paragraph of 2,000 words, one of which changes each frame, under 120
// counters of one to six digits that change in turn, a third of them each
// frame. The texts lay out into layouts other texts gave up: one that takes
// the paragraph's keeps no more room than a few times what its own text
// needs, so once the pools settle, in 120 frames, the bytes the texts hold
// grow by less than one paragraph's glyph room over 260 more frames.
fn texts_around_a_long_paragraph_hold_bounded_room() {
    const COUNTERS: usize = 120;
    const WORDS: usize = 2_000;
    let texts = |tick: MutableState<usize>| {
        let frame = tick.get();
        for index in 0..COUNTERS {
            let turn = (frame + index) / 3;
            let digits = u32::try_from(turn % 6).unwrap_or(0);
            Text(
                format!("{}", 10usize.pow(digits) + index),
                Modifier::empty(),
                TextStyle::default(),
            );
        }
        let mut paragraph = String::with_capacity(WORDS * 6);
        for word in 0..WORDS {
            if word == WORDS / 2 {
                write!(paragraph, "f{frame:05} ").expect("a String takes any text");
            } else {
                paragraph.push_str("word ");
            }
        }
        Text(paragraph, Modifier::empty(), TextStyle::default());
    };
    let held = |frames: usize| {
        let stats = changing_frames(texts, 8, frames);
        stats.bytes_allocated.cast_signed() - stats.bytes_deallocated.cast_signed()
    };
    let (settled, late) = (140, 400);
    let growth = held(late) - held(settled);
    // Eight bytes a glyph, five glyphs a word.
    let glyph_room = (WORDS * 5 * 8).cast_signed();
    println!("bytes the texts hold more from frame {settled} to {late}: {growth}");
    assert!(
        growth < glyph_room,
        "the texts hold {growth} more bytes from frame {settled} to {late}: room long texts left"
    );
}

// The recordings the runs under `layer` draw from, as a reader holds them.
fn recordings(layer: LayerRef<'_>, held: &mut Vec<Rc<CommandRecording>>) {
    for item in layer.items() {
        match item {
            ItemRef::Run(run) => held.push(Rc::clone(&run.recording)),
            ItemRef::Layer(child) | ItemRef::Leaf(child) => recordings(child, held),
            ItemRef::Draw(_) | ItemRef::Text(_) | ItemRef::Shape(_) => {}
        }
    }
}

// A node that draws behind its content and then around it.
fn drawn_around_content(modifier: Modifier, width: Rc<Cell<f32>>) -> Modifier {
    modifier
        .draw_behind(|scope| {
            let bounds = Rect::from_size(scope.size());
            scope.draw_round_rect_at(bounds, Brush::solid(Color::RED), CornerRadii::uniform(4.0));
        })
        .draw_with_content(move |scope| {
            scope.draw_content();
            let bar = Rect::from_size(Size::new(width.get(), 16.0));
            scope.draw_round_rect_at(bar, Brush::solid(Color::BLUE), CornerRadii::uniform(4.0));
        })
}

// A node that draws inside a clip, which the scene places as a draw group.
fn drawn_inside_a_clip(modifier: Modifier, width: Rc<Cell<f32>>) -> Modifier {
    modifier.draw_behind(move |scope| {
        let bounds = Rect::from_size(scope.size());
        let shown = Rect::from_size(Size::new(width.get(), 16.0));
        scope.clip_rect(shown, &mut |scope| {
            scope.draw_round_rect_at(bounds, Brush::solid(Color::BLUE), CornerRadii::uniform(4.0));
        });
    })
}

// A node that draws around its content, behind it inside a clip every other
// update: the behind half of the command turns from a run into a draw group
// and back.
fn drawn_around_content_in_a_clip_in_turn(modifier: Modifier, width: Rc<Cell<f32>>) -> Modifier {
    modifier.draw_with_content(move |scope| {
        let bar = Rect::from_size(Size::new(width.get(), 16.0));
        let mut fill = |scope: &mut dyn DrawScope| {
            scope.draw_round_rect_at(bar, Brush::solid(Color::RED), CornerRadii::uniform(4.0));
        };
        if width.get().rem_euclid(2.0) < 1.0 {
            scope.clip_rect(bar, &mut fill);
        } else {
            fill(scope);
        }
        scope.draw_content();
        scope.draw_round_rect_at(bar, Brush::solid(Color::BLUE), CornerRadii::uniform(4.0));
    })
}

// A node with the draws of `draws`, drawn again each update while a reader
// holds the recordings of the update before, as a picture does: each new
// recording takes the storage of one the reader let go of, so a steady
// update allocates nothing.
fn redraws_reuse_their_recordings(draws: fn(Modifier, Rc<Cell<f32>>) -> Modifier, what: &str) {
    let width = Rc::new(Cell::new(10.0f32));
    let drawn = Rc::clone(&width);
    let composition = cranpose_ui::run_test_composition(move || {
        Box(
            draws(
                Modifier::empty().size(Size::new(64.0, 16.0)),
                Rc::clone(&drawn),
            ),
            BoxSpec::default(),
            || {},
        );
    });
    let root = composition.root().expect("a composed root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    applier
        .compute_layout(root, Size::new(400.0, 400.0))
        .expect("layout");
    let mut graph = Scene::new();
    graph.rebuild_from_applier(&mut applier.borrow(), root);
    let mut held = Vec::with_capacity(16);
    let update = |graph: &mut Scene, held: &mut Vec<Rc<CommandRecording>>| {
        width.set(width.get() + 1.0);
        assert!(
            graph.update_from_applier(&mut applier.borrow(), root, &[(root, NodeUpdate::Draws)]),
            "the node draws again in place"
        );
        held.clear();
        recordings(graph.root_layer().expect("a scene"), held);
    };
    for _ in 0..6 {
        update(&mut graph, &mut held);
    }
    assert!(held.len() >= 2, "the node draws runs: {}", held.len());
    let region = Region::new(GLOBAL);
    for _ in 0..PASSES {
        update(&mut graph, &mut held);
    }
    let allocations = region.change().allocations;
    drop(held);
    applier.borrow().clear_runtime_handle();
    println!("allocations of {PASSES} redraws {what}: {allocations}");
    assert_eq!(allocations, 0, "a redraw {what} allocates");
}

struct CountingHitSink {
    hits: usize,
    max_path: usize,
}

impl HitGraphSink for CountingHitSink {
    fn push_hit(
        &mut self,
        _node_id: NodeId,
        capture_path: &[NodeId],
        _geometry: HitGeometry<'_>,
        _hit: &HitTestNode,
    ) {
        self.hits += 1;
        self.max_path = self.max_path.max(capture_path.len());
    }
}

#[derive(Clone, Copy)]
enum ClipMode {
    Unclipped,
    Clipped,
}

fn build_clickable_scene(depth: usize, clip: ClipMode) -> Scene {
    fn build(remaining: usize, clip: ClipMode) {
        let mut modifier = Modifier::empty()
            .size(Size::new(100.0, 100.0))
            .clickable(|_| {});
        if matches!(clip, ClipMode::Clipped) {
            modifier = modifier.clip_to_bounds();
        }
        Box(modifier, BoxSpec::default(), move || {
            if remaining > 1 {
                build(remaining - 1, clip);
            }
        });
    }
    let composition = cranpose_ui::run_test_composition(move || build(depth, clip));
    let root = composition.root().expect("composed root");
    let handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(handle);
    measure_layout_with_options(&applier, root, Size::new(200.0, 200.0), FRAME_LAYOUT)
        .expect("layout");
    let mut scene = Scene::new();
    scene.rebuild_from_applier(&mut applier.borrow(), root);
    applier.borrow().clear_runtime_handle();
    scene
}

fn public_collect_hits_reuses_scratch_and_keeps_short_capture_paths_inline() {
    let single = build_clickable_scene(1, ClipMode::Unclipped);
    let single_root = single.root_layer().expect("single root");
    let mut sink = CountingHitSink {
        hits: 0,
        max_path: 0,
    };
    let cold_region = Region::new(GLOBAL);
    collect_hits_from_graph(
        single_root,
        ProjectiveTransform::identity(),
        &mut sink,
        None,
    );
    let cold_allocs = cold_region.change().allocations;
    assert_eq!(
        (sink.hits, sink.max_path),
        (1, 1),
        "single clickable box hit count and inline path depth"
    );
    assert_eq!(cold_allocs, 0, "cold inline capture_path allocated");

    let deep = build_clickable_scene(10, ClipMode::Clipped);
    let deep_root = deep.root_layer().expect("deep root");
    collect_hits_from_graph(deep_root, ProjectiveTransform::identity(), &mut sink, None);
    sink.hits = 0;
    sink.max_path = 0;
    let warm_region = Region::new(GLOBAL);
    for _ in 0..20 {
        collect_hits_from_graph(deep_root, ProjectiveTransform::identity(), &mut sink, None);
    }
    let warm_allocs = warm_region.change().allocations;
    assert_eq!(
        (sink.hits, sink.max_path),
        (200, 10),
        "20 deep walks hit count and spilled path depth"
    );
    assert_eq!(warm_allocs, 0, "repeated collect_hits_from_graph allocated");
}

/// One test, so no other test's allocations land in these regions: the
/// counting allocator counts every thread.
fn scene_rebuilds_stay_within_their_allocation_budgets() {
    public_collect_hits_reuses_scratch_and_keeps_short_capture_paths_inline();
    rebuilding_a_cell_reuses_the_cell_it_replaces();
    rebuilding_the_graph_reuses_the_graph_it_replaces();
    updating_one_cell_reuses_the_dirty_node_map();
    a_row_scrolling_in_reuses_the_row_that_scrolled_out();
    a_text_changing_each_frame_reuses_its_string_and_layout();
    a_new_text_allocates_within_its_budget();
    texts_around_a_long_paragraph_hold_bounded_room();
    redraws_reuse_their_recordings(drawn_around_content, "around content");
    redraws_reuse_their_recordings(drawn_inside_a_clip, "inside a clip");
    redraws_reuse_their_recordings(
        drawn_around_content_in_a_clip_in_turn,
        "around content, in a clip in turn",
    );
    font_files::a_font_that_the_app_may_not_write_stays_in_its_file();
}

main_thread_test!(scene_rebuilds_stay_within_their_allocation_budgets);
