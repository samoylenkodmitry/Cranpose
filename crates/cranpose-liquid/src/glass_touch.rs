//! How a glass answers a finger, or a pointer that rests on it: it swells,
//! lights up around the finger and leans after it.

use std::{
    cell::{Cell, RefCell},
    fmt,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_animation::{Animatable, AnimationType, spring};
use cranpose_core::{MutableState, RuntimeHandle, State, mutableStateOfNeverEqual, remember};
use cranpose_foundation::{
    DelegatableNode, InvalidationKind, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState, PointerId, PointerInputNode, impl_pointer_input_node,
};
use cranpose_macros::composable;
use cranpose_ui::{Modifier, PointerEvent, PointerEventKind};
use cranpose_ui_graphics::{GraphicsLayer, Point, Size};

use crate::{material::GlassDynamics, motion::Press, thread_state, touch_answer::TouchAnswer};

/// How a glass answers a touch by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlassTouch {
    /// It stays as it is.
    #[default]
    Still,
    /// It swells, lights up around the finger and leans after it, as the
    /// interactive glass of iOS does. A button swells most, a tall card least.
    /// Of a glass on another glass only the upper one answers.
    Lift,
}

// How far a press reaches past the glass before it ends, in dp, as a button of
// iOS keeps its press.
const REACH: f32 = 70.0;
// A press inside a list lights the glass this late and swells it later still,
// so a scroll that starts on the glass does not move it.
const LIST_LIGHT_DELAY_MS: u64 = 80;
const LIST_LIFT_DELAY_MS: u64 = 150;
const HOVER_LIGHT: f32 = 0.35;
// The light of a tap that lifts before its press showed.
const TAP_LIGHT: f32 = 0.8;
// How far the light follows a finger past the edge, in dp.
const LIGHT_REACH: f32 = 16.0;

// The springs of a surface under one finger. Measured on the buttons of iOS.
pub(crate) struct Contact {
    runtime: RuntimeHandle,
    channels: RefCell<[Animatable<f32>; 4]>,
    // Where the press went down, from the middle of the surface.
    pub(crate) origin: Cell<(f32, f32)>,
}

impl Contact {
    pub(crate) fn new(runtime: RuntimeHandle) -> Self {
        Self {
            channels: RefCell::new(std::array::from_fn(|_| {
                Animatable::new(0.0, runtime.clone())
            })),
            runtime,
            origin: Cell::new((0.0, 0.0)),
        }
    }

    fn target(&self, channel: usize, value: f32, animation: AnimationType, time: Option<u64>) {
        crate::motion::retarget(
            &mut self.channels.borrow_mut()[channel],
            value,
            animation,
            time.or_else(|| self.runtime.last_frame_time_nanos()),
        );
    }

    pub(crate) fn pressed(&self, press: Press, time: Option<u64>) {
        self.pressed_after(press, 0, 0, time);
    }

    fn pressed_after(&self, press: Press, light_ms: u64, lift_ms: u64, time: Option<u64>) {
        let down = press.is_down();
        let geometry = if down {
            spring(0.65, 625.0).with_delay(28 + lift_ms)
        } else {
            spring(0.38, 250.0)
        };
        self.target(0, f32::from(down), geometry, time);
        self.lit(f32::from(down), light_ms, time);
        if !down {
            self.moved(0.0, 0.0, time);
        }
    }

    // Lights the surface up to `light`, or lets it go dark.
    fn lit(&self, light: f32, delay_ms: u64, time: Option<u64>) {
        let stiffness = if light > 0.0 { 4000.0 } else { 160.0 };
        self.target(1, light, spring(1.0, stiffness).with_delay(delay_ms), time);
    }

    // Shows the light of a tap at once, from which it fades.
    fn flash(&self) {
        let mut channels = self.channels.borrow_mut();
        if channels[1].state().get_non_reactive() < TAP_LIGHT {
            channels[1].snapTo(TAP_LIGHT);
        }
    }

    pub(crate) fn moved(&self, x: f32, y: f32, time: Option<u64>) {
        self.target(2, x, spring(1.0, 400.0), time);
        self.target(3, y, spring(1.0, 400.0), time);
    }

    // Where the press went down on a surface of `size`.
    pub(crate) fn began(&self, size: Size) -> Point {
        let (x, y) = self.origin.get();
        Point::new(size.width * 0.5 + x, size.height * 0.5 + y)
    }

    // The lift, the light and the way of the finger from its press.
    pub(crate) fn states(&self) -> [State<f32>; 4] {
        let channels = self.channels.borrow();
        std::array::from_fn(|index| channels[index].state())
    }
}

// What one glass knows of the pointers over it. It holds no springs until the
// first one comes, because most glass on a screen is never touched.
pub(crate) struct TouchedGlass {
    runtime: RuntimeHandle,
    size: Rc<Cell<Size>>,
    contact: MutableState<Option<Rc<Contact>>>,
    finger: Cell<Option<(PointerId, Point)>>,
    hovered: Cell<bool>,
    last: RefCell<Option<PointerEvent>>,
}

#[composable]
pub(crate) fn rememberTouchedGlass() -> Rc<TouchedGlass> {
    remember(|| {
        Rc::new(TouchedGlass {
            runtime: cranpose_core::with_current_composer(|composer| composer.runtime_handle()),
            size: Rc::new(Cell::new(Size::ZERO)),
            contact: mutableStateOfNeverEqual(None),
            finger: Cell::new(None),
            hovered: Cell::new(false),
            last: RefCell::new(None),
        })
    })
    .with(Rc::clone)
}

impl TouchedGlass {
    // The layer around the glass, which swells and leans it.
    pub(crate) fn layer(&self) -> GraphicsLayer {
        let Some(contact) = self.contact.get() else {
            return GraphicsLayer::default();
        };
        let [lift, _, x, y] = contact.states().map(|state| state.get());
        let size = self.size.get();
        TouchAnswer::of(size).layer(size, lift, (x, y))
    }

    // `dynamics` of a glass that grows under the finger, as `layer` draws it.
    pub(crate) fn grown(&self, mut dynamics: GlassDynamics) -> GlassDynamics {
        if let Some(contact) = self.contact.get() {
            let [lift, ..] = contact.states();
            let growth = TouchAnswer::of(self.size.get()).scale(lift.get());
            dynamics.growth = (growth != 1.0).then_some(growth);
        }
        dynamics
    }

    // `dynamics` with the light of the finger.
    pub(crate) fn light_up(&self, mut dynamics: GlassDynamics) -> GlassDynamics {
        let Some(contact) = self.contact.get() else {
            return dynamics;
        };
        let [_, light, x, y] = contact.states().map(|state| state.get());
        if light <= 0.0 {
            return dynamics;
        }
        let size = self.size.get();
        let start = contact.began(size);
        let answer = TouchAnswer::of(size);
        dynamics.contact_light = answer.spot;
        dynamics.touch_radius_dp = Some(answer.radius);
        dynamics.touch = Some((
            (start.x + x).clamp(-LIGHT_REACH, size.width + LIGHT_REACH),
            (start.y + y).clamp(-LIGHT_REACH, size.height + LIGHT_REACH),
            light.min(1.0) * answer.glow,
        ));
        dynamics
    }

    pub(crate) fn watch(self: &Rc<Self>, modifier: Modifier) -> Modifier {
        modifier
            .report_size(Rc::clone(&self.size))
            .then(Modifier::with_element(WatchElement(Rc::clone(self))))
            .own_indication()
    }

    fn springs(&self) -> Rc<Contact> {
        if let Some(contact) = self.contact.get_non_reactive() {
            return contact;
        }
        let contact = Rc::new(Contact::new(self.runtime.clone()));
        self.contact.set(Some(Rc::clone(&contact)));
        contact
    }

    fn see(self: &Rc<Self>, event: &PointerEvent) {
        // A scroll that takes the gesture consumes a move after this glass saw it.
        let taken = self
            .last
            .take()
            .is_some_and(|last| last.kind == PointerEventKind::Move && last.is_consumed());
        match event.kind {
            PointerEventKind::Enter if event.source.supports_hover() => self.hover_begins(event),
            PointerEventKind::Exit if self.hovered.replace(false) => {
                if self.finger.get().is_none() {
                    self.springs().lit(0.0, 0, event.animation_time_nanos);
                }
            }
            PointerEventKind::Down => self.press(event),
            PointerEventKind::Move => self.follow(event, taken),
            PointerEventKind::Up if self.holds(event) => {
                if !taken && !self.left(event) {
                    self.springs().flash();
                }
                self.let_go(event.animation_time_nanos);
            }
            PointerEventKind::Cancel if self.holds(event) => {
                self.let_go(event.animation_time_nanos);
            }
            _ => {}
        }
        if self.finger.get().is_some() {
            *self.last.borrow_mut() = Some(event.clone());
        }
    }

    fn hover_begins(&self, event: &PointerEvent) {
        self.hovered.set(true);
        let contact = self.springs();
        self.start_at(&contact, event);
        contact.lit(HOVER_LIGHT, 0, event.animation_time_nanos);
    }

    fn press(self: &Rc<Self>, event: &PointerEvent) {
        if self.finger.get().is_some() || event.is_consumed() || !self.claims(event) {
            return;
        }
        self.finger.set(Some((event.id, event.travelled_to())));
        let contact = self.springs();
        self.start_at(&contact, event);
        let in_list = event.in_scrollable_container() && event.source.is_touch_like();
        let (light, lift) = if in_list {
            (LIST_LIGHT_DELAY_MS, LIST_LIFT_DELAY_MS)
        } else {
            (0, 0)
        };
        contact.pressed_after(Press::Down, light, lift, event.animation_time_nanos);
    }

    // Whether no glass above this one answers the press already.
    fn claims(self: &Rc<Self>, event: &PointerEvent) -> bool {
        thread_state::with(|state| {
            let mut touched = state.touched_glass.borrow_mut();
            let taken = touched.upgrade().is_some_and(|glass| glass.holds(event));
            if !taken {
                *touched = Rc::downgrade(self);
            }
            !taken
        })
    }

    fn start_at(&self, contact: &Contact, event: &PointerEvent) {
        let size = self.size.get();
        contact.origin.set((
            event.position.x - size.width * 0.5,
            event.position.y - size.height * 0.5,
        ));
    }

    fn follow(&self, event: &PointerEvent, taken: bool) {
        match self.finger.get() {
            Some((id, start)) if id == event.id => {
                if taken || event.is_consumed() || self.left(event) {
                    self.let_go(event.animation_time_nanos);
                } else {
                    let way = event.travelled_to() - start;
                    self.springs()
                        .moved(way.x, way.y, event.animation_time_nanos);
                }
            }
            None if self.hovered.get() => {
                let contact = self.springs();
                let size = self.size.get();
                let start = contact.began(size);
                contact.moved(
                    event.position.x - start.x,
                    event.position.y - start.y,
                    event.animation_time_nanos,
                );
            }
            _ => {}
        }
    }

    fn holds(&self, event: &PointerEvent) -> bool {
        self.finger.get().is_some_and(|(id, _)| id == event.id)
    }

    fn left(&self, event: &PointerEvent) -> bool {
        let (at, size) = (event.position, self.size.get());
        at.x < -REACH || at.y < -REACH || at.x > size.width + REACH || at.y > size.height + REACH
    }

    fn let_go(&self, time: Option<u64>) {
        self.finger.set(None);
        let contact = self.springs();
        contact.pressed(Press::Up, time);
        if self.hovered.get() {
            contact.lit(HOVER_LIGHT, 0, time);
        }
    }
}

#[derive(Clone)]
struct WatchElement(Rc<TouchedGlass>);

impl fmt::Debug for WatchElement {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("WatchElement")
    }
}

impl PartialEq for WatchElement {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Hash for WatchElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "glassTouch".hash(state);
    }
}

struct WatchNode {
    dispatch: Rc<dyn Fn(PointerEvent)>,
    state: NodeState,
}

fn dispatch_to(glass: &Rc<TouchedGlass>) -> Rc<dyn Fn(PointerEvent)> {
    let glass = Rc::clone(glass);
    Rc::new(move |event| glass.see(&event))
}

impl ModifierNodeElement for WatchElement {
    type Node = WatchNode;

    fn create(&self) -> Self::Node {
        WatchNode {
            dispatch: dispatch_to(&self.0),
            state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.dispatch = dispatch_to(&self.0);
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::POINTER_INPUT
    }
}

impl ModifierNode for WatchNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        context.invalidate(InvalidationKind::PointerInput);
    }

    impl_pointer_input_node!();
}

impl DelegatableNode for WatchNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl PointerInputNode for WatchNode {
    fn pointer_input_handler(&self) -> Option<Rc<dyn Fn(PointerEvent)>> {
        Some(Rc::clone(&self.dispatch))
    }
}
