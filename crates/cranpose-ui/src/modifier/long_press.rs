use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::{Rc, Weak},
    time::Duration,
};

use cranpose_core::{NodeId, current_runtime_handle, internal::FrameCallbackRegistration};
use cranpose_foundation::{
    DRAG_THRESHOLD, DelegatableNode, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState, PointerEvent, PointerEventKind, PointerId, PointerInputNode,
    gesture_constants::LONG_PRESS_TIMEOUT_NANOS, impl_pointer_input_node,
};
use cranpose_ui_graphics::Point;

use super::{Modifier, inspector_metadata};
use crate::render_state::{AppContext, current_app_context};

/// A step of the drag that a long press starts, with the pointer's place in
/// the window. The steps are the callbacks of Compose's
/// `detectDragGesturesAfterLongPress`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DragAfterLongPress {
    /// The press rested for the long press time.
    Start(Point),
    /// The held pointer moved.
    Drag(Point),
    /// The pointer lifted.
    End(Point),
    /// The platform took the pointer away.
    Cancel,
}

pub(crate) type OnDrag = Rc<dyn Fn(DragAfterLongPress)>;

impl Modifier {
    /// Calls `on_drag` when a press rests on this node for `long_press`
    /// without moving, then for every move of the held pointer and for its
    /// end, wherever the pointer goes. Compose's
    /// `detectDragGesturesAfterLongPress`.
    ///
    /// The press then belongs to this node: the controls inside it see the
    /// press cancelled and do not click when it ends. Of two such nodes, one
    /// inside the other, the inner one takes the press. Say what the long
    /// press does with [`Modifier::on_long_click`], for a screen reader.
    pub fn drag_after_long_press(
        self,
        long_press: Duration,
        on_drag: impl Fn(DragAfterLongPress) + 'static,
    ) -> Self {
        self.then(
            Self::with_element(LongPressElement {
                rest_nanos: u64::try_from(long_press.as_nanos()).unwrap_or(u64::MAX),
                on_drag: Rc::new(on_drag),
            })
            .with_inspector_metadata(inspector_metadata("longPress", |_| {})),
        )
    }

    /// Calls `action` when a press rests on this node for the long press
    /// time without moving, and offers a screen reader the same action
    /// under `label`, as Compose's `combinedClickable(onLongClick)` does.
    ///
    /// The press then belongs to this node: the controls inside it see the
    /// press cancelled and do not click when it ends.
    ///
    /// Example: `Modifier::empty().on_long_press("Show tooltip", move || shown.set(true))`
    pub fn on_long_press(self, label: impl Into<String>, action: impl Fn() + 'static) -> Self {
        let action: Rc<dyn Fn()> = Rc::new(action);
        let reader = Rc::clone(&action);
        self.drag_after_long_press(
            Duration::from_nanos(LONG_PRESS_TIMEOUT_NANOS),
            move |step| {
                if let DragAfterLongPress::Start(_) = step {
                    action();
                }
            },
        )
        .on_long_click(label, move || {
            reader();
            true
        })
    }
}

#[derive(Clone)]
struct LongPressElement {
    rest_nanos: u64,
    on_drag: OnDrag,
}

impl std::fmt::Debug for LongPressElement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("LongPressElement")
    }
}

impl PartialEq for LongPressElement {
    fn eq(&self, other: &Self) -> bool {
        self.rest_nanos == other.rest_nanos && Rc::ptr_eq(&self.on_drag, &other.on_drag)
    }
}

impl Hash for LongPressElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "longPress".hash(state);
        self.rest_nanos.hash(state);
    }
}

impl ModifierNodeElement for LongPressElement {
    type Node = LongPressNode;

    fn create(&self) -> Self::Node {
        let press = Rc::new(LongPress::new(self.rest_nanos, Rc::clone(&self.on_drag)));
        let dispatch_press = Rc::clone(&press);
        LongPressNode {
            dispatch: Rc::new(move |event| LongPress::on_event(&dispatch_press, &event)),
            press,
            state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.press.rest_nanos.set(self.rest_nanos);
        node.press.set_on_drag(Rc::clone(&self.on_drag));
    }

    fn always_update(&self) -> bool {
        true
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::POINTER_INPUT
    }
}

#[derive(Clone, Copy)]
enum Phase {
    // No press, or one that moved before it became a long press.
    Idle,
    // Down at `origin`. `since` is the first frame time after the press went
    // down: frames and events keep different clocks.
    Resting { origin: Point, since: Option<u64> },
    // A long press. The claim that gives the press to this node cancels every
    // handler in its path, this one included, and `claimed` says that this
    // cancel is still to come.
    Dragging { claimed: bool },
}

// One held press and the frame timer that turns it into a long press.
pub(crate) struct LongPress {
    rest_nanos: Cell<u64>,
    on_drag: RefCell<OnDrag>,
    node: Cell<Option<NodeId>>,
    phase: Cell<Phase>,
    // The pointer that holds the press: the first one that went down. The others pass by until
    // it lifts.
    holder: Cell<Option<PointerId>>,
    context: RefCell<Weak<AppContext>>,
    timer: RefCell<Option<FrameCallbackRegistration>>,
}

impl LongPress {
    pub(crate) fn new(rest_nanos: u64, on_drag: OnDrag) -> Self {
        Self {
            rest_nanos: Cell::new(rest_nanos),
            on_drag: RefCell::new(on_drag),
            node: Cell::new(None),
            phase: Cell::new(Phase::Idle),
            holder: Cell::new(None),
            context: RefCell::new(Weak::new()),
            timer: RefCell::new(None),
        }
    }

    // The node that a rested press is given to.
    pub(crate) fn set_node(&self, node: Option<NodeId>) {
        self.node.set(node);
    }

    pub(crate) fn set_on_drag(&self, on_drag: OnDrag) {
        *self.on_drag.borrow_mut() = on_drag;
    }

    // Whether a press has rested long enough and has not ended.
    pub(crate) fn drags(&self) -> bool {
        matches!(self.phase.get(), Phase::Dragging { .. })
    }

    pub(crate) fn on_event(press: &Rc<Self>, event: &PointerEvent) {
        if press.holder.get().is_some_and(|held| held != event.id) {
            return;
        }
        match (event.kind, press.phase.get()) {
            (PointerEventKind::Down, _) if !event.is_consumed() => Self::begin(press, event),
            (PointerEventKind::Move, Phase::Dragging { .. }) => {
                event.consume();
                press.tell(DragAfterLongPress::Drag(event.global_position));
            }
            (PointerEventKind::Move, Phase::Resting { origin, .. }) => {
                let to = event.global_position;
                let moved = (to.x - origin.x).hypot(to.y - origin.y) > DRAG_THRESHOLD;
                if moved || event.is_consumed() {
                    press.end();
                }
            }
            (PointerEventKind::Up, phase) => {
                press.end();
                if let Phase::Dragging { .. } = phase {
                    event.consume();
                    press.tell(DragAfterLongPress::End(event.global_position));
                }
            }
            (PointerEventKind::Cancel, Phase::Dragging { claimed: true }) => {
                press.phase.set(Phase::Dragging { claimed: false });
            }
            (PointerEventKind::Cancel, phase) => {
                press.end();
                if let Phase::Dragging { .. } = phase {
                    press.tell(DragAfterLongPress::Cancel);
                }
            }
            _ => {}
        }
    }

    fn tell(&self, step: DragAfterLongPress) {
        let on_drag = Rc::clone(&self.on_drag.borrow());
        on_drag(step);
    }

    fn begin(press: &Rc<Self>, event: &PointerEvent) {
        press.end();
        let Some(runtime) = current_runtime_handle() else {
            return;
        };
        press.phase.set(Phase::Resting {
            origin: event.global_position,
            since: None,
        });
        press.holder.set(Some(event.id));
        *press.context.borrow_mut() = current_app_context()
            .as_ref()
            .map_or_else(Weak::new, Rc::downgrade);
        Self::watch(press, &runtime);
    }

    // Checks on each frame whether the press has rested long enough.
    fn watch(press: &Rc<Self>, runtime: &cranpose_core::RuntimeHandle) {
        let weak = Rc::downgrade(press);
        let next = runtime.clone();
        let registration = runtime.frame_clock().with_frame_nanos(move |frame_nanos| {
            let Some(press) = weak.upgrade() else {
                return;
            };
            press.timer.borrow_mut().take();
            let Phase::Resting { origin, since } = press.phase.get() else {
                return;
            };
            let since = since.unwrap_or(frame_nanos);
            press.phase.set(Phase::Resting {
                origin,
                since: Some(since),
            });
            let rested = frame_nanos.saturating_sub(since) >= press.rest_nanos.get();
            if !rested || !press.claim() {
                Self::watch(&press, &next);
                return;
            }
            press.tell(DragAfterLongPress::Start(origin));
        });
        *press.timer.borrow_mut() = Some(registration);
    }

    // Takes the rested press for this node. Returns false while another node
    // claims a press in this frame: a node inside this one that took the
    // same press cancels it here next.
    fn claim(&self) -> bool {
        let claim = match (
            self.context.borrow().upgrade(),
            self.node.get(),
            self.holder.get(),
        ) {
            (Some(context), Some(node), Some(holder)) => Some(context.claim_pointer(node, holder)),
            _ => None,
        };
        if claim == Some(false) {
            return false;
        }
        self.phase.set(Phase::Dragging {
            claimed: claim.is_some(),
        });
        true
    }

    fn end(&self) {
        self.timer.borrow_mut().take();
        self.phase.set(Phase::Idle);
        self.holder.set(None);
    }
}

struct LongPressNode {
    dispatch: Rc<dyn Fn(PointerEvent)>,
    press: Rc<LongPress>,
    state: NodeState,
}

impl ModifierNode for LongPressNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        self.press.set_node(context.node_id());
        context.invalidate(cranpose_foundation::InvalidationKind::PointerInput);
    }

    fn on_detach(&mut self) {
        self.press.end();
        self.press.set_node(None);
    }

    impl_pointer_input_node!();
}

impl DelegatableNode for LongPressNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl PointerInputNode for LongPressNode {
    fn pointer_input_handler(&self) -> Option<Rc<dyn Fn(PointerEvent)>> {
        Some(Rc::clone(&self.dispatch))
    }
}
