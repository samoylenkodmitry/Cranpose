use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
    time::{Duration, Instant},
};

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_foundation::{
    DelegatableNode, DrawModifierNode, ModifierNode, ModifierNodeElement, NodeCapabilities,
    NodeDrawClosure, NodeState,
    lazy::{LazyListScope, LazyListState, rememberLazyListState},
};
use cranpose_macros::composable;
use cranpose_render_common::{RenderScene, Renderer, graph_scene::Scene};
use cranpose_ui::{Box, BoxSpec, Column, ColumnSpec, LazyColumn, LazyColumnSpec, Modifier};
use cranpose_ui_graphics::Size;

// What each slice factory call costs on the shell's idle prefetch clock, a
// manual one the tests advance: the passes cost what the scheduling rule
// sees, whatever the machine's speed.
const SLICE_FACTORY_COST: Duration = Duration::from_millis(160);

thread_local! {
    static CLOCK_START: Instant = Instant::now();
    static CLOCK_ELAPSED: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}

fn manual_now() -> Instant {
    CLOCK_START.with(|start| *start) + CLOCK_ELAPSED.with(Cell::get)
}

#[derive(Default)]
struct EmptyRenderer(Scene);

impl Renderer for EmptyRenderer {
    type Scene = Scene;
    type Error = std::convert::Infallible;

    fn scene(&self) -> &Self::Scene {
        &self.0
    }

    fn scene_mut(&mut self) -> &mut Self::Scene {
        &mut self.0
    }

    fn rebuild_scene_from_applier(
        &mut self,
        _applier: &mut cranpose_core::MemoryApplier,
        _root: cranpose_core::NodeId,
        _viewport: Size,
    ) -> Result<(), Self::Error> {
        self.0.clear();
        Ok(())
    }
}

struct SliceFactoryNode {
    state: NodeState,
    calls: Rc<Cell<usize>>,
}

impl DelegatableNode for SliceFactoryNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for SliceFactoryNode {
    cranpose_foundation::impl_modifier_node!(draw);
}

impl DrawModifierNode for SliceFactoryNode {
    fn create_draw_closure(&self) -> Option<NodeDrawClosure> {
        self.calls.set(self.calls.get() + 1);
        CLOCK_ELAPSED.with(|elapsed| elapsed.set(elapsed.get() + SLICE_FACTORY_COST));
        Some(Rc::new(|_| {}))
    }
}

// A row's factory: a reused row of another index takes a new one, whose
// slices its next warm-up collects.
struct SliceFactoryElement {
    calls: Rc<Cell<usize>>,
    index: usize,
}

impl std::fmt::Debug for SliceFactoryElement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("SliceFactoryElement")
    }
}

impl PartialEq for SliceFactoryElement {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.calls, &other.calls) && self.index == other.index
    }
}

impl Eq for SliceFactoryElement {}

impl Hash for SliceFactoryElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Rc::as_ptr(&self.calls).hash(state);
        self.index.hash(state);
    }
}

impl ModifierNodeElement for SliceFactoryElement {
    type Node = SliceFactoryNode;

    fn create(&self) -> Self::Node {
        SliceFactoryNode {
            state: NodeState::new(),
            calls: Rc::clone(&self.calls),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.calls = Rc::clone(&self.calls);
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::DRAW
    }
}

#[composable]
fn PrefetchScreen(
    state_capture: Rc<RefCell<Option<LazyListState>>>,
    slice_factory_calls: Rc<Cell<usize>>,
) {
    let state = rememberLazyListState();
    *state_capture.borrow_mut() = Some(state);
    PrefetchList(state, 100, 120.0, slice_factory_calls);
}

#[composable]
fn TwoListPrefetchScreen(
    state_capture: Rc<RefCell<Option<[LazyListState; 2]>>>,
    slice_factory_calls: Rc<Cell<usize>>,
) {
    let long_list_state = rememberLazyListState();
    let short_list_state = rememberLazyListState();
    *state_capture.borrow_mut() = Some([long_list_state, short_list_state]);
    Column(
        Modifier::empty().size_points(320.0, 120.0),
        ColumnSpec::new(),
        move || {
            PrefetchList(long_list_state, 100, 60.0, Rc::clone(&slice_factory_calls));
            PrefetchList(short_list_state, 8, 60.0, Rc::clone(&slice_factory_calls));
        },
    );
}

#[composable]
fn PrefetchList(
    state: LazyListState,
    item_count: usize,
    height: f32,
    slice_factory_calls: Rc<Cell<usize>>,
) {
    let mut spec = LazyColumnSpec::new();
    spec.beyond_bounds_item_count = 0;
    LazyColumn(
        Modifier::empty().size_points(320.0, height),
        state,
        spec,
        move |scope| {
            scope.items(item_count, {
                let slice_factory_calls = Rc::clone(&slice_factory_calls);
                move |index| {
                    let modifier = Modifier::with_element(SliceFactoryElement {
                        calls: Rc::clone(&slice_factory_calls),
                        index,
                    })
                    .size_points(320.0, 40.0);
                    Box(modifier, BoxSpec::default(), || {});
                }
            });
        },
    );
}

fn drive_until_prefetch_is_pending(
    shell: &mut AppShell<EmptyRenderer>,
    states: &[LazyListState],
) -> bool {
    for _ in 0..12 {
        for state in states {
            let _ = state.dispatch_scroll_delta(-120.0);
        }
        shell.update();
        if shell
            .app_context()
            .enter(cranpose_ui::has_lazy_prefetch_requests)
        {
            return true;
        }
    }
    false
}

fn shell_with(content: impl FnMut() + 'static) -> AppShell<EmptyRenderer> {
    let mut shell = AppShell::new_with_size(
        EmptyRenderer::default(),
        location_key(file!(), line!(), column!()),
        content,
        (320, 120),
        (320.0, 120.0),
    );
    shell.set_idle_prefetch_clock(manual_now);
    shell.update();
    shell
}

fn run_one_idle_pass(shell: &mut AppShell<EmptyRenderer>, deadline: Option<Instant>) -> Duration {
    let started = manual_now();
    let mut frame_checks = 0;
    assert!(shell.run_idle_prefetch(deadline, |_| {
        frame_checks += 1;
        frame_checks > 1
    }));
    manual_now() - started
}

#[test]
fn idle_prefetch_budget_accounts_for_slice_warming_before_starting_another_pass() {
    let state_capture = Rc::new(RefCell::new(None));
    let slice_factory_calls = Rc::new(Cell::new(0));
    let mut shell = shell_with({
        let state_capture = Rc::clone(&state_capture);
        let slice_factory_calls = Rc::clone(&slice_factory_calls);
        move || {
            PrefetchScreen(Rc::clone(&state_capture), Rc::clone(&slice_factory_calls));
        }
    });
    let state = (*state_capture.borrow()).expect("the list state is composed");

    assert!(
        drive_until_prefetch_is_pending(&mut shell, &[state]),
        "scrolling leaves an item for idle prefetch"
    );
    // The frames collected the slices of the rows they measured: count the
    // rows the idle passes warm.
    slice_factory_calls.set(0);

    let first_pass_cost = run_one_idle_pass(&mut shell, None);
    assert_eq!(slice_factory_calls.get(), 1);
    assert!(
        shell
            .app_context()
            .enter(cranpose_ui::has_lazy_prefetch_requests),
        "the list still has another deferred item"
    );

    let deadline = manual_now() + first_pass_cost * 3 / 4;
    assert!(
        !shell.run_idle_prefetch(Some(deadline), |_| false),
        "a later pass must be rejected when its known full cost exceeds the remaining wait"
    );
    assert_eq!(
        slice_factory_calls.get(),
        1,
        "the rejected pass does not warm another row"
    );
}

#[test]
fn idle_prefetch_cost_scales_with_lists_pending_after_a_multi_list_pass() {
    let state_capture = Rc::new(RefCell::new(None));
    let slice_factory_calls = Rc::new(Cell::new(0));
    let mut shell = shell_with({
        let state_capture = Rc::clone(&state_capture);
        let slice_factory_calls = Rc::clone(&slice_factory_calls);
        move || {
            TwoListPrefetchScreen(Rc::clone(&state_capture), Rc::clone(&slice_factory_calls));
        }
    });
    let states = (*state_capture.borrow()).expect("both list states are composed");
    assert!(drive_until_prefetch_is_pending(&mut shell, &states));
    slice_factory_calls.set(0);

    let first_pass_cost = run_one_idle_pass(&mut shell, None);
    assert_eq!(slice_factory_calls.get(), 2);
    assert!(
        shell
            .app_context()
            .enter(cranpose_ui::has_lazy_prefetch_requests),
        "the long list still has a deferred item"
    );

    let deadline = manual_now() + first_pass_cost * 3 / 4;
    assert!(
        !shell.run_idle_prefetch(Some(deadline), |_| false),
        "the prior full pass remains the estimate until a smaller pass is measured"
    );
    assert_eq!(slice_factory_calls.get(), 2);

    let single_list_pass_cost = run_one_idle_pass(&mut shell, None);
    assert_eq!(slice_factory_calls.get(), 3);

    let deadline = manual_now() + first_pass_cost * 3 / 4;
    assert!(
        single_list_pass_cost < deadline.saturating_duration_since(manual_now()),
        "the one-list pass is materially cheaper than the two-list pass"
    );
    run_one_idle_pass(&mut shell, Some(deadline));
    assert_eq!(slice_factory_calls.get(), 4);
}
