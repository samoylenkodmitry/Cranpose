// The baselines of children are worked out when a parent or a modifier reads
// them. The first read, however late, gives what a layout that read them from
// the start has. Once read, a baseline that changes measures its reader again;
// one that nobody reads measures no parent again.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use cranpose_core::{MutableState, mutableStateOf, rememberMovableContentOf};
use cranpose_foundation::{
    LayoutModifierNode, ModifierNode, ModifierNodeContext, ModifierNodeElement, NodeCapabilities,
    NodeState,
};
use cranpose_ui::{
    AlignmentLines, Box, BoxSpec, BoxWithConstraints, Column, ColumnSpec, Constraints, Layout,
    LayoutModifierMeasureResult, Measurable, MeasureResult, Modifier, Size, TestComposition,
    composable,
};
use cranpose_ui_layout::{Measurables, MeasurePolicy, MeasureScope, Placement};

use crate::text_measured_layout_integration::layout_composition;

const VIEWPORT: Size = Size {
    width: 300.0,
    height: 400.0,
};
const TILE: Size = Size {
    width: 40.0,
    height: 50.0,
};

type Lines = (Option<f32>, Option<f32>);

fn as_pair(lines: AlignmentLines) -> Lines {
    (lines.first_baseline(), lines.last_baseline())
}

macro_rules! intrinsics_of_a_tile {
    () => {
        fn min_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            TILE.width
        }
        fn max_intrinsic_width(&self, _: Measurables<'_>, _: f32) -> f32 {
            TILE.width
        }
        fn min_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            TILE.height
        }
        fn max_intrinsic_height(&self, _: Measurables<'_>, _: f32) -> f32 {
            TILE.height
        }
    };
}

// A leaf of one size, whatever its baselines.
#[derive(Clone, Copy, PartialEq)]
struct Tile {
    first: f32,
    last: f32,
}

impl MeasurePolicy for Tile {
    fn measure(&self, _: &dyn MeasureScope, _: Measurables<'_>, _: Constraints) -> MeasureResult {
        MeasureResult::new(TILE, Vec::new())
            .with_alignment_lines(AlignmentLines::new(Some(self.first), Some(self.last)))
    }

    intrinsics_of_a_tile!();
}

// What a reader measured: one entry for each measure.
#[derive(Clone, Default)]
struct Log(Rc<RefCell<Vec<Vec<Lines>>>>);

impl PartialEq for Log {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Log {
    fn measures(&self) -> usize {
        self.0.borrow().len()
    }

    fn last(&self) -> Vec<Lines> {
        self.0.borrow().last().cloned().expect("a measure")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reads {
    Nothing,
    Baselines,
}

// Lays its children out one under another and reads the baselines of each.
#[derive(Clone, PartialEq)]
struct Reader {
    reads: Reads,
    log: Log,
}

impl MeasurePolicy for Reader {
    fn measure(
        &self,
        _: &dyn MeasureScope,
        measurables: Measurables<'_>,
        constraints: Constraints,
    ) -> MeasureResult {
        let mut size = Size::ZERO;
        let mut lines = Vec::new();
        let mut placements = Vec::new();
        for child in measurables {
            let placeable = child.measure(constraints.loosen());
            if self.reads == Reads::Baselines {
                lines.push(as_pair(placeable.alignment_lines()));
            }
            placements.push(Placement::new(placeable.node_id(), 0.0, size.height, 0.0));
            size.width = size.width.max(placeable.width());
            size.height += placeable.height();
        }
        self.log.0.borrow_mut().push(lines);
        MeasureResult::new(size, placements)
    }

    intrinsics_of_a_tile!();
}

// A modifier that reads the baselines of its content as it measures it.
#[derive(Clone)]
struct ReadsContent(Rc<Cell<Lines>>);

impl std::fmt::Debug for ReadsContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReadsContent")
    }
}

impl PartialEq for ReadsContent {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ReadsContent {}

impl std::hash::Hash for ReadsContent {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        Rc::as_ptr(&self.0).hash(state);
    }
}

struct ReadsContentNode {
    seen: Rc<Cell<Lines>>,
    state: NodeState,
}

impl cranpose_foundation::DelegatableNode for ReadsContentNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for ReadsContentNode {
    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for ReadsContentNode {
    fn measure(
        &self,
        _: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        let content = measurable.measure(constraints);
        self.seen.set(as_pair(content.alignment_lines()));
        LayoutModifierMeasureResult::with_size(Size::new(content.width(), content.height()))
    }
}

impl ModifierNodeElement for ReadsContent {
    type Node = ReadsContentNode;

    fn create(&self) -> ReadsContentNode {
        ReadsContentNode {
            seen: Rc::clone(&self.0),
            state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut ReadsContentNode) {
        node.seen = Rc::clone(&self.0);
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Scene {
    baseline: f32,
    second_child: bool,
    padding: f32,
}

const SCENE: Scene = Scene {
    baseline: 20.0,
    second_child: true,
    padding: 3.0,
};

// Text in padding, in an offset, in a subcomposition and in a chain that keeps
// coordinators.
#[composable]
fn Children(scene: MutableState<Scene>, seen: Rc<Cell<Lines>>) {
    let now = scene.get();
    let tile = move || {
        let last = now.baseline + 7.0;
        Layout(
            Modifier::empty(),
            Tile {
                first: now.baseline,
                last,
            },
            || {},
        );
    };
    Box(
        Modifier::empty().padding(now.padding),
        BoxSpec::default(),
        move || {
            Column(
                Modifier::empty().offset(4.0, 6.0),
                ColumnSpec::default(),
                move || {
                    tile();
                    if now.second_child {
                        tile();
                    }
                },
            );
        },
    );
    BoxWithConstraints(Modifier::empty().padding(5.0), move |_| tile());
    Box(
        Modifier::empty()
            .padding(2.0)
            .then(Modifier::with_element(ReadsContent(seen)))
            .padding(now.padding),
        BoxSpec::default(),
        move || {
            Box(Modifier::empty().padding(1.0), BoxSpec::default(), tile);
        },
    );
}

struct Harness {
    composition: TestComposition,
    scene: MutableState<Scene>,
    reads: MutableState<Reads>,
    log: Log,
    seen: Rc<Cell<Lines>>,
}

impl Harness {
    fn new(scene: Scene, reads: Reads) -> Self {
        let log = Log::default();
        let seen = Rc::new(Cell::new((None, None)));
        let states = Rc::new(Cell::new(None));
        let composition = cranpose_ui::run_test_composition({
            let (log, seen, states) = (log.clone(), Rc::clone(&seen), Rc::clone(&states));
            move || {
                let held =
                    cranpose_core::remember(|| (mutableStateOf(scene), mutableStateOf(reads)));
                let (scene, reads) = held.with(|states| *states);
                states.set(Some((scene, reads)));
                let policy = Reader {
                    reads: reads.get(),
                    log: log.clone(),
                };
                let seen = Rc::clone(&seen);
                Layout(Modifier::empty(), policy, move || {
                    Children(scene, Rc::clone(&seen));
                });
            }
        });
        let (scene, reads) = states.get().expect("the states");
        let mut harness = Self {
            composition,
            scene,
            reads,
            log,
            seen,
        };
        harness.lay_out();
        harness
    }

    fn lay_out(&mut self) {
        while self
            .composition
            .process_invalid_scopes()
            .expect("recompose")
        {}
        layout_composition(&mut self.composition, VIEWPORT);
    }

    fn show(&mut self, scene: Scene) {
        self.scene.set(scene);
        self.lay_out();
    }
}

const STEPS: [Scene; 5] = [
    SCENE,
    Scene {
        baseline: 26.0,
        ..SCENE
    },
    Scene {
        baseline: 26.0,
        second_child: false,
        ..SCENE
    },
    Scene {
        padding: 8.0,
        ..SCENE
    },
    Scene {
        baseline: 31.0,
        ..SCENE
    },
];

#[test]
fn a_late_first_read_gives_what_a_layout_that_always_read_has() {
    let padded = |scene: Scene, around: f32, below: f32| {
        let first = scene.baseline + around;
        (Some(first), Some(first + 7.0 + below))
    };
    for late in 0..STEPS.len() {
        let mut kept = Harness::new(STEPS[0], Reads::Nothing);
        for (step, scene) in STEPS.into_iter().enumerate() {
            if step == late {
                kept.reads.set(Reads::Baselines);
            }
            kept.show(scene);
            if step < late {
                continue;
            }
            let second = if scene.second_child { TILE.height } else { 0.0 };
            let expected = [
                padded(scene, scene.padding + 6.0, second),
                padded(scene, 5.0, 0.0),
                padded(scene, 2.0 + scene.padding + 1.0, 0.0),
            ];
            let at = format!("read from step {late}, at step {step}");
            assert_eq!(kept.log.last(), expected, "{at}");
            let fresh = Harness::new(scene, Reads::Baselines);
            assert_eq!(fresh.log.last(), expected, "{at}, composed anew");
            assert_eq!(
                kept.seen.get(),
                padded(scene, scene.padding + 1.0, 0.0),
                "{at}: what the modifier reads of its content"
            );
        }
    }
}

#[test]
fn a_baseline_that_changes_measures_only_its_reader_again() {
    let mut reader = Harness::new(SCENE, Reads::Baselines);
    let mut other = Harness::new(SCENE, Reads::Nothing);
    let measures = (reader.log.measures(), other.log.measures());
    let changed = Scene {
        baseline: SCENE.baseline + 4.0,
        ..SCENE
    };
    let before = reader.log.last();
    reader.show(changed);
    other.show(changed);
    assert!(
        reader.log.measures() > measures.0,
        "the reader measures again"
    );
    let moved: Vec<Lines> = before
        .into_iter()
        .map(|(first, last)| (first.map(|y| y + 4.0), last.map(|y| y + 4.0)))
        .collect();
    assert_eq!(reader.log.last(), moved);
    assert_eq!(
        other.log.measures(),
        measures.1,
        "a parent that reads no baseline keeps its measure"
    );
}

#[composable]
fn Shelf(log: Log, content: Option<cranpose_core::MovableContent>) {
    let policy = Reader {
        reads: Reads::Baselines,
        log,
    };
    Layout(Modifier::empty(), policy, move || {
        let content = content.clone();
        Box(Modifier::empty(), BoxSpec::default(), move || {
            if let Some(content) = &content {
                content.show();
            }
        });
    });
}

// A tile that moves between two readers, and leaves, leaves no baseline.
#[test]
fn a_child_that_moved_or_left_gives_its_old_parent_no_baseline() {
    let (left, right) = (Log::default(), Log::default());
    let state = Rc::new(Cell::new(None));
    let mut composition = cranpose_ui::run_test_composition({
        let (left, right, state) = (left.clone(), right.clone(), Rc::clone(&state));
        move || {
            let place = cranpose_core::remember(|| mutableStateOf(0)).with(|place| *place);
            state.set(Some(place));
            let tile = rememberMovableContentOf(|| {
                let policy = Tile {
                    first: 20.0,
                    last: 27.0,
                };
                Layout(Modifier::empty(), policy, || {});
            });
            let at = |index| (place.get() == index).then(|| tile.clone());
            let shelves = [(left.clone(), at(0)), (right.clone(), at(1))];
            Column(Modifier::empty(), ColumnSpec::default(), move || {
                for (log, content) in shelves.clone() {
                    Shelf(log, content);
                }
            });
        }
    });
    let place = state.get().expect("the state");
    let (tile, none) = ((Some(20.0), Some(27.0)), (None, None));
    for (index, expected) in [
        (0, (tile, none)),
        (1, (none, tile)),
        (2, (none, none)),
        (0, (tile, none)),
    ] {
        place.set(index);
        while composition.process_invalid_scopes().expect("recompose") {}
        layout_composition(&mut composition, VIEWPORT);
        assert_eq!(
            (left.last(), right.last()),
            (vec![expected.0], vec![expected.1]),
            "with the tile at {index}"
        );
    }
}
