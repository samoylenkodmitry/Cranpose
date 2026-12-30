use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_foundation::{
    DRAG_THRESHOLD, DelegatableNode, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState, PointerEvent, PointerEventKind, PointerId, PointerInputNode,
    impl_pointer_input_node,
};
use cranpose_ui_graphics::Point;

use super::{Modifier, inspector_metadata};
use crate::tap_counter::TapCounter;

type OnDoubleClick = Rc<dyn Fn(Point)>;

impl Modifier {
    /// Calls `handler` when the component receives two consecutive taps within
    /// the platform double-tap timeout and slop radius, passing the second
    /// tap's local coordinates.
    ///
    /// Single taps are left unconsumed so normal click handlers and child links
    /// continue to work; the confirming second tap is consumed after firing
    /// `handler`, mirroring Jetpack Compose's `combinedClickable(onDoubleClick)`.
    pub fn on_double_click(self, handler: impl Fn(Point) + 'static) -> Self {
        self.then(
            Self::with_element(DoubleClickElement {
                on_double_click: Rc::new(handler),
            })
            .with_inspector_metadata(inspector_metadata("doubleClick", |info| {
                info.add_property("onDoubleClick", "provided");
            })),
        )
    }
}

#[derive(Clone)]
struct DoubleClickElement {
    on_double_click: OnDoubleClick,
}

impl std::fmt::Debug for DoubleClickElement {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("DoubleClickElement")
    }
}

impl PartialEq for DoubleClickElement {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.on_double_click, &other.on_double_click)
    }
}

impl Hash for DoubleClickElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "doubleClick".hash(state);
    }
}

impl ModifierNodeElement for DoubleClickElement {
    type Node = DoubleClickNode;

    fn create(&self) -> Self::Node {
        let state = Rc::new(DoubleClickState::new(Rc::clone(&self.on_double_click)));
        let dispatch_state = Rc::clone(&state);
        DoubleClickNode {
            dispatch: Rc::new(move |event| dispatch_state.on_event(&event)),
            detector: state,
            node_state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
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

struct DoubleClickState {
    on_double_click: RefCell<OnDoubleClick>,
    press: Cell<Press>,
    taps: TapCounter,
}

impl DoubleClickState {
    fn new(on_double_click: OnDoubleClick) -> Self {
        Self {
            on_double_click: RefCell::new(on_double_click),
            press: Cell::new(Press::Idle),
            taps: TapCounter::default(),
        }
    }

    fn reset(&self) {
        self.press.set(Press::Idle);
        self.taps.clear();
    }

    fn on_event(&self, event: &PointerEvent) {
        if let Press::Down { id, .. } | Press::Cancelled { id } = self.press.get()
            && id != event.id
            && event.kind != PointerEventKind::Cancel
        {
            return;
        }
        if event.is_consumed() {
            if matches!(event.kind, PointerEventKind::Up | PointerEventKind::Cancel) {
                self.press.set(Press::Idle);
            } else if let Press::Down { id, .. } = self.press.get() {
                self.press.set(Press::Cancelled { id });
            }
            return;
        }
        match event.kind {
            PointerEventKind::Down => {
                self.press.set(Press::Down {
                    origin: event.travelled_to(),
                    id: event.id,
                });
            }
            PointerEventKind::Move => {
                if let Press::Down { origin, id } = self.press.get()
                    && (event.travelled_to() - origin).distance() > DRAG_THRESHOLD
                {
                    self.press.set(Press::Cancelled { id });
                }
            }
            PointerEventKind::Up => {
                let valid = matches!(
                    self.press.replace(Press::Idle),
                    Press::Down { origin, .. }
                        if (event.travelled_to() - origin).distance() <= DRAG_THRESHOLD
                );
                if !valid {
                    return;
                }
                let count = self
                    .taps
                    .count_at(event.uptime(), event.global_position, event.source);
                if count >= 2 {
                    self.taps.clear();
                    event.consume();
                    let handler = Rc::clone(&self.on_double_click.borrow());
                    handler(event.position);
                } else {
                    self.taps
                        .record(event.uptime(), event.global_position, event.source, 1);
                }
            }
            PointerEventKind::Cancel => {
                self.press.set(Press::Idle);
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
