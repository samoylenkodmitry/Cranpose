use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{RuntimeHandle, current_runtime_handle, internal::FrameCallbackRegistration};
use cranpose_foundation::{
    DRAG_THRESHOLD, DelegatableNode, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState, PointerEvent, PointerEventKind, PointerId, PointerInputNode,
    SemanticsConfiguration, SemanticsCustomAction, impl_pointer_input_node,
};
use cranpose_ui_graphics::Point;

use super::{Modifier, inspector_metadata};
use crate::tap_counter::TapCounter;

type OnClick = Rc<dyn Fn(Point)>;
type OnDoubleClick = Rc<dyn Fn(Point)>;

// Jetpack Compose / Android `ViewConfiguration.doubleTapTimeoutMillis` (300 ms).
const DOUBLE_TAP_TIMEOUT_NANOS: u64 = 300_000_000;

impl Modifier {
    /// Calls `handler` when the component receives two consecutive taps within
    /// the platform double-tap timeout and slop radius, passing the second
    /// tap's local coordinates.
    ///
    /// Single taps are left unconsumed so normal click handlers and child links
    /// continue to work; the confirming second tap is consumed after firing
    /// `handler`. When single-click and double-click must be mutually exclusive
    /// on the same component (for example opening a menu on single tap versus
    /// quick-reacting on double tap), use [`Modifier::combined_clickable`].
    pub fn on_double_click(self, handler: impl Fn(Point) + 'static) -> Self {
        self.then(
            Self::with_element(DoubleClickElement {
                on_click: None,
                on_double_click: Rc::new(handler),
            })
            .with_inspector_metadata(inspector_metadata("doubleClick", |info| {
                info.add_property("onDoubleClick", "provided");
            })),
        )
    }

    /// Handles single taps and double taps on the same component without
    /// firing `on_click` before the double-tap window closes, matching Jetpack
    /// Compose's `Modifier.combinedClickable(onClick, onDoubleClick)`.
    ///
    /// A confirming second tap within 300 ms and the tap slop invokes only
    /// `on_double_click`. When no second tap arrives in time, `on_click` runs
    /// with the first tap's local coordinates. Screen readers and assistive
    /// click actions invoke `on_click` directly.
    pub fn combined_clickable(
        self,
        on_click: impl Fn(Point) + 'static,
        on_double_click: impl Fn(Point) + 'static,
    ) -> Self {
        let on_click: OnClick = Rc::new(on_click);
        let semantic_click = Rc::clone(&on_click);
        self.then(
            Self::with_element(DoubleClickElement {
                on_click: Some(on_click),
                on_double_click: Rc::new(on_double_click),
            })
            .with_inspector_metadata(inspector_metadata(
                "combinedClickable",
                |info| {
                    info.add_property("onClick", "provided");
                    info.add_property("onDoubleClick", "provided");
                },
            )),
        )
        .then(
            Self::empty().semantics(move |config: &mut SemanticsConfiguration| {
                config.is_clickable = true;
                let action = Rc::clone(&semantic_click);
                config.on_click = Some(SemanticsCustomAction::new("", move || {
                    action(Point::ZERO);
                }));
            }),
        )
        .focusable()
    }
}

#[derive(Clone)]
struct DoubleClickElement {
    on_click: Option<OnClick>,
    on_double_click: OnDoubleClick,
}

impl std::fmt::Debug for DoubleClickElement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DoubleClickElement")
    }
}

impl PartialEq for DoubleClickElement {
    fn eq(&self, other: &Self) -> bool {
        self.on_click.is_some() == other.on_click.is_some()
    }
}

impl Hash for DoubleClickElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "doubleClick".hash(state);
        self.on_click.is_some().hash(state);
    }
}

impl ModifierNodeElement for DoubleClickElement {
    type Node = DoubleClickNode;

    fn create(&self) -> Self::Node {
        let state = Rc::new(DoubleClickState::new(
            self.on_click.clone(),
            Rc::clone(&self.on_double_click),
        ));
        let dispatch_state = Rc::clone(&state);
        DoubleClickNode {
            dispatch: Rc::new(move |event| DoubleClickState::on_event(&dispatch_state, &event)),
            detector: state,
            node_state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.detector
            .on_click
            .borrow_mut()
            .clone_from(&self.on_click);
        *node.detector.on_double_click.borrow_mut() = Rc::clone(&self.on_double_click);
    }

    fn always_update(&self) -> bool {
        true
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::POINTER_INPUT
    }
}

#[derive(Clone, Copy)]
enum Press {
    Idle,
    Down { origin: Point, id: PointerId },
    Cancelled { id: PointerId },
}

#[derive(Clone, Copy)]
struct PendingClick {
    position: Point,
    since: Option<u64>,
}

struct DoubleClickState {
    on_click: RefCell<Option<OnClick>>,
    on_double_click: RefCell<OnDoubleClick>,
    press: Cell<Press>,
    taps: TapCounter,
    pending_click: Cell<Option<PendingClick>>,
    timer: RefCell<Option<FrameCallbackRegistration>>,
}

impl DoubleClickState {
    fn new(on_click: Option<OnClick>, on_double_click: OnDoubleClick) -> Self {
        Self {
            on_click: RefCell::new(on_click),
            on_double_click: RefCell::new(on_double_click),
            press: Cell::new(Press::Idle),
            taps: TapCounter::default(),
            pending_click: Cell::new(None),
            timer: RefCell::new(None),
        }
    }

    fn clear_pending_click(&self) {
        self.timer.borrow_mut().take();
        self.pending_click.set(None);
    }

    fn reset(&self) {
        self.clear_pending_click();
        self.press.set(Press::Idle);
        self.taps.clear();
    }

    fn fire_click(&self, position: Point) {
        let handler = self.on_click.borrow().clone();
        if let Some(on_click) = handler {
            on_click(position);
        }
    }

    fn schedule_click(state: &Rc<Self>, position: Point) {
        state.clear_pending_click();
        let Some(runtime) = current_runtime_handle() else {
            state.fire_click(position);
            return;
        };
        state.pending_click.set(Some(PendingClick {
            position,
            since: None,
        }));
        Self::watch_pending_click(state, &runtime);
    }

    fn watch_pending_click(state: &Rc<Self>, runtime: &RuntimeHandle) {
        let weak = Rc::downgrade(state);
        let next = runtime.clone();
        let registration = runtime.frame_clock().with_frame_nanos(move |frame_nanos| {
            let Some(state) = weak.upgrade() else {
                return;
            };
            state.timer.borrow_mut().take();
            let Some(pending) = state.pending_click.get() else {
                return;
            };
            let since = pending.since.unwrap_or(frame_nanos);
            if frame_nanos.saturating_sub(since) < DOUBLE_TAP_TIMEOUT_NANOS {
                state.pending_click.set(Some(PendingClick {
                    position: pending.position,
                    since: Some(since),
                }));
                Self::watch_pending_click(&state, &next);
                return;
            }
            state.pending_click.set(None);
            state.taps.clear();
            state.fire_click(pending.position);
        });
        *state.timer.borrow_mut() = Some(registration);
    }

    fn handle_down(&self, event: &PointerEvent) {
        // Pause any pending single-click timer while a potential second tap is pressed.
        if self.pending_click.get().is_some() {
            if self.taps.in_place(event.global_position) {
                self.timer.borrow_mut().take();
            } else {
                self.clear_pending_click();
                self.taps.clear();
            }
        }
        self.press.set(Press::Down {
            origin: event.travelled_to(),
            id: event.id,
        });
    }

    fn handle_up(state: &Rc<Self>, event: &PointerEvent) {
        let valid = matches!(
            state.press.replace(Press::Idle),
            Press::Down { origin, .. }
                if (event.travelled_to() - origin).distance() <= DRAG_THRESHOLD
        );
        if !valid {
            state.clear_pending_click();
            return;
        }
        let count = state
            .taps
            .count_at(event.uptime(), event.global_position, event.source);
        if count >= 2 {
            state.clear_pending_click();
            state.taps.clear();
            event.consume();
            let handler = Rc::clone(&state.on_double_click.borrow());
            handler(event.position);
            return;
        }
        state
            .taps
            .record(event.uptime(), event.global_position, event.source, 1);
        if state.on_click.borrow().is_some() {
            event.consume();
            Self::schedule_click(state, event.position);
        }
    }

    fn on_event(state: &Rc<Self>, event: &PointerEvent) {
        if let Press::Down { id, .. } | Press::Cancelled { id } = state.press.get()
            && id != event.id
            && event.kind != PointerEventKind::Cancel
        {
            return;
        }
        if event.is_consumed() {
            if matches!(event.kind, PointerEventKind::Up | PointerEventKind::Cancel) {
                state.press.set(Press::Idle);
            } else if let Press::Down { id, .. } = state.press.get() {
                state.press.set(Press::Cancelled { id });
            }
            return;
        }
        match event.kind {
            PointerEventKind::Down => state.handle_down(event),
            PointerEventKind::Move => {
                if let Press::Down { origin, id } = state.press.get()
                    && (event.travelled_to() - origin).distance() > DRAG_THRESHOLD
                {
                    state.clear_pending_click();
                    state.taps.clear();
                    state.press.set(Press::Cancelled { id });
                }
            }
            PointerEventKind::Up => Self::handle_up(state, event),
            PointerEventKind::Cancel => {
                state.clear_pending_click();
                state.press.set(Press::Idle);
            }
            _ => {}
        }
    }
}

struct DoubleClickNode {
    dispatch: Rc<dyn Fn(PointerEvent)>,
    detector: Rc<DoubleClickState>,
    node_state: NodeState,
}

impl ModifierNode for DoubleClickNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        context.invalidate(cranpose_foundation::InvalidationKind::PointerInput);
    }

    fn on_detach(&mut self) {
        self.detector.reset();
    }

    impl_pointer_input_node!();
}

impl DelegatableNode for DoubleClickNode {
    fn node_state(&self) -> &NodeState {
        &self.node_state
    }
}

impl PointerInputNode for DoubleClickNode {
    fn pointer_input_handler(&self) -> Option<Rc<dyn Fn(PointerEvent)>> {
        Some(Rc::clone(&self.dispatch))
    }
}

#[cfg(test)]
#[path = "../tests/double_click_tests.rs"]
mod tests;
