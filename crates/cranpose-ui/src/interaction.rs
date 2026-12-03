#![expect(non_snake_case, reason = "names follow Compose's casing")]

use std::{
    cell::RefCell,
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::{
    OwnedMutableState, RuntimeCell, RuntimeHandle, State, collections::map::HashSet,
    current_runtime_handle, internal::FrameCallbackRegistration, remember, with_current_composer,
};
use cranpose_foundation::{
    DRAG_THRESHOLD, DelegatableNode, InvalidationKind, ModifierNode, ModifierNodeContext,
    ModifierNodeElement, NodeCapabilities, NodeState, PointerId, PointerInputNode,
    TAP_INDICATION_DELAY_NANOS,
};

use crate::{
    composable,
    modifier::{Modifier, Point, PointerEvent, PointerEventKind, inspector_metadata},
};

/// Records the press and hover interactions of the nodes bound to it, and exposes them as state.
#[derive(Clone, Copy)]
pub struct MutableInteractionSource {
    inner: RuntimeCell<MutableInteractionSourceInner>,
}

struct MutableInteractionSourceInner {
    next_id: RefCell<u64>,
    active_presses: RefCell<HashSet<u64>>,
    active_hovers: RefCell<HashSet<u64>>,
    pressed: OwnedMutableState<bool>,
    hovered: OwnedMutableState<bool>,
    last_interaction: OwnedMutableState<Option<Interaction>>,
}

/// One event an interaction source received.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Interaction {
    /// A press, release or cancel of a press.
    Press(PressInteraction),
    /// A hover enter or exit.
    Hover(HoverInteraction),
}

/// The pointer resting over a node: Compose's `HoverInteraction`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HoverInteraction {
    /// A pointer came to rest over a node.
    Enter(HoverInteractionEnter),
    /// A pointer left a node it was resting over.
    Exit(HoverInteractionExit),
}

/// A pointer came to rest over a node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoverInteractionEnter {
    id: u64,
}

/// The pointer that [`Self::enter`] reported left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoverInteractionExit {
    /// The enter that this exit ends.
    pub enter: HoverInteractionEnter,
}

/// The events of one press on a node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PressInteraction {
    /// The pointer went down on the node.
    Press(PressInteractionPress),
    /// The pointer went up after a press.
    Release(PressInteractionRelease),
    /// The press ended without a release, for example because a parent consumed the gesture.
    Cancel(PressInteractionCancel),
}

/// A pointer went down on a node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressInteractionPress {
    id: u64,
    /// Where the pointer went down, in the node's local coordinates in logical pixels.
    pub press_position: Point,
}

/// A press that ended with the pointer going up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressInteractionRelease {
    /// The press that ended.
    pub press: PressInteractionPress,
}

/// A press that ended without the pointer going up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressInteractionCancel {
    /// The press that ended.
    pub press: PressInteractionPress,
}

impl MutableInteractionSource {
    /// Creates a source bound to the runtime of the composition that is active now.
    pub fn new() -> Self {
        let runtime = with_current_composer(cranpose_core::Composer::runtime_handle);
        Self::with_runtime(runtime)
    }

    /// Creates a source bound to `runtime`, for use outside composition.
    pub fn with_runtime(runtime: RuntimeHandle) -> Self {
        Self {
            inner: RuntimeCell::with_runtime(
                MutableInteractionSourceInner {
                    next_id: RefCell::new(1),
                    active_presses: RefCell::new(HashSet::default()),
                    active_hovers: RefCell::new(HashSet::default()),
                    pressed: OwnedMutableState::with_runtime(false, runtime.clone()),
                    hovered: OwnedMutableState::with_runtime(false, runtime.clone()),
                    last_interaction: OwnedMutableState::with_runtime(None, runtime.clone()),
                },
                runtime,
            ),
        }
    }

    fn inner(&self) -> Rc<MutableInteractionSourceInner> {
        self.inner.get()
    }

    /// Returns an id that is stable for this source and differs from the ids of other sources.
    pub fn id(&self) -> u64 {
        let mut hasher = cranpose_core::hash::default::new();
        self.inner.hash(&mut hasher);
        hasher.finish()
    }

    /// The next id this source hands an interaction.
    fn next_id(&self) -> u64 {
        let inner = self.inner();
        let mut next_id = inner.next_id.borrow_mut();
        let id = *next_id;
        *next_id = id.saturating_add(1);
        id
    }

    /// Reports a press at `press_position` in the node's local coordinates, in logical pixels, and
    /// returns the press to end with [`Self::release`] or [`Self::cancel`].
    pub fn press(&self, press_position: Point) -> PressInteractionPress {
        let press = PressInteractionPress {
            id: self.next_id(),
            press_position,
        };
        self.emit(Interaction::Press(PressInteraction::Press(press)));
        press
    }

    /// Reports that `press` ended with the pointer going up.
    pub fn release(&self, press: PressInteractionPress) {
        self.emit(Interaction::Press(PressInteraction::Release(
            PressInteractionRelease { press },
        )));
    }

    /// Reports that `press` ended without the pointer going up.
    pub fn cancel(&self, press: PressInteractionPress) {
        self.emit(Interaction::Press(PressInteraction::Cancel(
            PressInteractionCancel { press },
        )));
    }

    /// Reports that a pointer came to rest over a node, Compose's
    /// `emit(HoverInteraction.Enter())`, and returns the enter to end it
    /// with.
    pub fn enter_hover(&self) -> HoverInteractionEnter {
        let enter = HoverInteractionEnter { id: self.next_id() };
        self.emit(Interaction::Hover(HoverInteraction::Enter(enter)));
        enter
    }

    /// Reports that the pointer `enter` reported left.
    pub fn exit_hover(&self, enter: HoverInteractionEnter) {
        self.emit(Interaction::Hover(HoverInteraction::Exit(
            HoverInteractionExit { enter },
        )));
    }

    /// Records `interaction` and updates the pressed and hovered state to match.
    pub fn emit(&self, interaction: Interaction) {
        let Some(inner) = self.inner.try_get() else {
            return;
        };
        inner.last_interaction.set(Some(interaction));
        let (active, state, id, starts) = match interaction {
            Interaction::Press(press) => {
                let (id, starts) = match press {
                    PressInteraction::Press(press) => (press.id, true),
                    PressInteraction::Release(release) => (release.press.id, false),
                    PressInteraction::Cancel(cancel) => (cancel.press.id, false),
                };
                (&inner.active_presses, &inner.pressed, id, starts)
            }
            Interaction::Hover(hover) => {
                let (id, starts) = match hover {
                    HoverInteraction::Enter(enter) => (enter.id, true),
                    HoverInteraction::Exit(exit) => (exit.enter.id, false),
                };
                (&inner.active_hovers, &inner.hovered, id, starts)
            }
        };
        let any = {
            let mut active = active.borrow_mut();
            if starts {
                active.insert(id);
            } else {
                active.remove(&id);
            }
            !active.is_empty()
        };
        if state.get_non_reactive() != any {
            state.set(any);
        }
    }

    /// Returns whether the interaction source is currently pressed as a
    /// reactive [`State`].
    ///
    /// Mirrors Jetpack Compose: `InteractionSource.collectIsPressedAsState()`.
    ///
    /// The value flips to `true` when a `PressInteraction::Press` is emitted
    /// and back to `false` once every active press has seen a matching
    /// `PressInteraction::Release` or `PressInteraction::Cancel`. Reading the
    /// returned state inside a composable subscribes the enclosing recompose
    /// scope, so the composable recomposes whenever the pressed state changes.
    pub fn collectIsPressedAsState(&self) -> State<bool> {
        self.inner().pressed.as_state()
    }

    /// Returns whether a pointer rests over a node of this source as a
    /// reactive [`State`]: `true` from a `HoverInteraction::Enter` until
    /// every enter has seen its `HoverInteraction::Exit`.
    ///
    /// Mirrors Jetpack Compose: `InteractionSource.collectIsHoveredAsState()`.
    pub fn collectIsHoveredAsState(&self) -> State<bool> {
        self.inner().hovered.as_state()
    }

    /// Returns the interaction that happened last, or `None` before the first one, as a reactive
    /// [`State`].
    pub fn collectLastInteractionAsState(&self) -> State<Option<Interaction>> {
        self.inner().last_interaction.as_state()
    }
}

impl PressInteractionPress {
    /// Returns the id of this press, which differs from the id of every other interaction of the
    /// source.
    pub fn id(&self) -> u64 {
        self.id
    }
}

impl HoverInteractionEnter {
    /// Returns the id of this enter, which differs from the id of every other interaction of the
    /// source.
    pub fn id(&self) -> u64 {
        self.id
    }
}

impl std::fmt::Debug for MutableInteractionSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MutableInteractionSource")
            .field("id", &self.id())
            .finish()
    }
}

impl PartialEq for MutableInteractionSource {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl Eq for MutableInteractionSource {}

impl Default for MutableInteractionSource {
    fn default() -> Self {
        Self::new()
    }
}

/// Returns an interaction source that stays the same across recompositions.
#[composable]
pub fn rememberMutableInteractionSource() -> MutableInteractionSource {
    let runtime = with_current_composer(|composer| composer.runtime_handle());
    remember(move || MutableInteractionSource::with_runtime(runtime)).with(|source| *source)
}

/// Free-function form of
/// [`MutableInteractionSource::collectIsPressedAsState`].
///
/// Mirrors Jetpack Compose: `InteractionSource.collectIsPressedAsState()`.
///
/// Returns a reactive [`State`] derived from the press interactions emitted
/// by `interaction_source`: `true` between `PressInteraction::Press` and the
/// matching `PressInteraction::Release`/`PressInteraction::Cancel`.
pub fn collect_is_pressed_as_state(interaction_source: &MutableInteractionSource) -> State<bool> {
    interaction_source.collectIsPressedAsState()
}

/// Free-function form of
/// [`MutableInteractionSource::collectIsHoveredAsState`].
///
/// Mirrors Jetpack Compose: `InteractionSource.collectIsHoveredAsState()`.
pub fn collect_is_hovered_as_state(interaction_source: &MutableInteractionSource) -> State<bool> {
    interaction_source.collectIsHoveredAsState()
}

impl Modifier {
    /// Reports presses on this node to `interaction_source`: a press when the primary pointer
    /// goes down, a release when it goes up, and a cancel when another handler consumes the
    /// event or the gesture is cancelled.
    pub fn press_interaction_source(self, interaction_source: MutableInteractionSource) -> Self {
        self.interaction_node("pressInteractionSource", interaction_source, PressTracker)
    }

    /// Reports the pointer resting over this node to `interaction_source` as
    /// a `HoverInteraction::Enter`, and its leaving as the matching
    /// `HoverInteraction::Exit`, while `enabled`. Disabling the node or
    /// removing it ends a hover it reported. Compose's
    /// `Modifier.hoverable(interactionSource, enabled)`.
    ///
    /// Example: `let hovered = source.collectIsHoveredAsState();` and
    /// `Modifier::empty().hoverable(source, true)` on the row it tints.
    pub fn hoverable(self, interaction_source: MutableInteractionSource, enabled: bool) -> Self {
        self.interaction_node("hoverable", interaction_source, HoverTracker { enabled })
    }

    fn interaction_node<T: InteractionTracker>(
        self,
        name: &'static str,
        interaction_source: MutableInteractionSource,
        tracker: T,
    ) -> Self {
        let source_id = interaction_source.id();
        let modifier = Self::with_element(InteractionElement {
            interaction_source,
            tracker,
        })
        .with_inspector_metadata(inspector_metadata(name, move |info| {
            info.add_property("sourceId", source_id.to_string());
        }));
        self.then(modifier)
    }
}

// What a pointer node reports to an interaction source: which pointer
// events start and end the interaction it tracks, and how to end one
// early.
trait InteractionTracker: Copy + PartialEq + std::fmt::Debug + Hash + 'static {
    type State: Default + 'static;

    fn handle(
        self,
        source: MutableInteractionSource,
        state: &Rc<RefCell<Self::State>>,
        event: &PointerEvent,
    );

    fn end(source: MutableInteractionSource, state: &RefCell<Self::State>);
}

#[derive(Clone, Copy, Default)]
enum PressPhase {
    #[default]
    Idle,
    Pending {
        pointer: PointerId,
        position: Point,
        travel_origin: Point,
    },
    Pressed {
        pointer: PointerId,
        press: PressInteractionPress,
    },
}

impl PressPhase {
    fn holder(self) -> Option<PointerId> {
        match self {
            Self::Idle => None,
            Self::Pending { pointer, .. } | Self::Pressed { pointer, .. } => Some(pointer),
        }
    }
}

#[derive(Default)]
struct PressState {
    phase: PressPhase,
    delay_started_nanos: Option<u64>,
    delay_timer: Option<FrameCallbackRegistration>,
}

impl PressState {
    fn take_phase(&mut self) -> PressPhase {
        self.delay_timer.take();
        self.delay_started_nanos = None;
        std::mem::take(&mut self.phase)
    }
}

fn watch_press_delay(
    source: MutableInteractionSource,
    state: &Rc<RefCell<PressState>>,
    runtime: &RuntimeHandle,
) {
    let weak = Rc::downgrade(state);
    let next = runtime.clone();
    let registration = runtime.frame_clock().with_frame_nanos(move |frame_nanos| {
        let Some(state) = weak.upgrade() else {
            return;
        };
        let ready = {
            let mut inner = state.borrow_mut();
            inner.delay_timer.take();
            let PressPhase::Pending {
                pointer, position, ..
            } = inner.phase
            else {
                inner.delay_started_nanos = None;
                return;
            };
            let started = inner.delay_started_nanos.unwrap_or(frame_nanos);
            inner.delay_started_nanos = Some(started);
            if frame_nanos.saturating_sub(started) < TAP_INDICATION_DELAY_NANOS {
                None
            } else {
                inner.delay_started_nanos = None;
                Some((pointer, position))
            }
        };
        let Some((pointer, position)) = ready else {
            watch_press_delay(source, &state, &next);
            return;
        };
        let press = source.press(position);
        state.borrow_mut().phase = PressPhase::Pressed { pointer, press };
    });
    state.borrow_mut().delay_timer = Some(registration);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PressTracker;

impl InteractionTracker for PressTracker {
    type State = PressState;

    // The first pointer that goes down holds the press. The others pass by until it lifts, as a
    // second finger does, and as the other controller of a headset does.
    fn handle(
        self,
        source: MutableInteractionSource,
        state: &Rc<RefCell<PressState>>,
        event: &PointerEvent,
    ) {
        if state
            .borrow()
            .phase
            .holder()
            .is_some_and(|holder| holder != event.id)
        {
            return;
        }
        if event.is_consumed() {
            if let PressPhase::Pressed { press, .. } = state.borrow_mut().take_phase() {
                source.cancel(press);
            }
            return;
        }
        match event.kind {
            PointerEventKind::Down => {
                if !matches!(state.borrow().phase, PressPhase::Idle) {
                    return;
                }
                if event.in_scrollable_container()
                    && let Some(runtime) = current_runtime_handle()
                {
                    {
                        let mut inner = state.borrow_mut();
                        inner.delay_timer.take();
                        inner.delay_started_nanos = None;
                        inner.phase = PressPhase::Pending {
                            pointer: event.id,
                            position: event.position,
                            travel_origin: event.travelled_to(),
                        };
                    }
                    watch_press_delay(source, state, &runtime);
                } else {
                    let press = source.press(event.position);
                    state.borrow_mut().phase = PressPhase::Pressed {
                        pointer: event.id,
                        press,
                    };
                }
            }
            PointerEventKind::Move => {
                let mut inner = state.borrow_mut();
                if let PressPhase::Pending { travel_origin, .. } = inner.phase
                    && (event.travelled_to() - travel_origin).distance() > DRAG_THRESHOLD
                {
                    inner.take_phase();
                }
            }
            PointerEventKind::Up => {
                let ended = state.borrow_mut().take_phase();
                match ended {
                    PressPhase::Pending { position, .. } => {
                        let press = source.press(position);
                        source.release(press);
                    }
                    PressPhase::Pressed { press, .. } => source.release(press),
                    PressPhase::Idle => {}
                }
            }
            PointerEventKind::Cancel => {
                if let PressPhase::Pressed { press, .. } = state.borrow_mut().take_phase() {
                    source.cancel(press);
                }
            }
            PointerEventKind::Scroll
            | PointerEventKind::Zoom
            | PointerEventKind::RotaryScrollPre
            | PointerEventKind::RotaryScroll
            | PointerEventKind::Enter
            | PointerEventKind::Exit
            | PointerEventKind::ButtonDown(_)
            | PointerEventKind::ButtonUp(_) => {}
        }
    }

    fn end(source: MutableInteractionSource, state: &RefCell<PressState>) {
        if let PressPhase::Pressed { press, .. } = state.borrow_mut().take_phase() {
            source.cancel(press);
        }
    }
}

#[derive(Default)]
struct HoverState {
    active: Option<HoverInteractionEnter>,
    pointers: Vec<PointerId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct HoverTracker {
    enabled: bool,
}

impl InteractionTracker for HoverTracker {
    type State = HoverState;

    // The node stays hovered while any hover-capable pointer is over it.
    fn handle(
        self,
        source: MutableInteractionSource,
        state: &Rc<RefCell<HoverState>>,
        event: &PointerEvent,
    ) {
        match event.kind {
            PointerEventKind::Enter if self.enabled && event.source.supports_hover() => {
                let needs_enter = {
                    let mut inner = state.borrow_mut();
                    if !inner.pointers.contains(&event.id) {
                        inner.pointers.push(event.id);
                    }
                    inner.active.is_none()
                };
                if needs_enter {
                    let enter = source.enter_hover();
                    state.borrow_mut().active = Some(enter);
                }
            }
            // A move over a node that saw no enter starts the hover, but it names no pointer: a
            // finger that joins another sends moves and never an exit.
            PointerEventKind::Move if self.enabled && event.source.supports_hover() => {
                if state.borrow().active.is_none() {
                    let enter = source.enter_hover();
                    state.borrow_mut().active = Some(enter);
                }
            }
            PointerEventKind::Exit => {
                let exited = {
                    let mut inner = state.borrow_mut();
                    inner.pointers.retain(|id| *id != event.id);
                    if inner.pointers.is_empty() {
                        inner.active.take()
                    } else {
                        None
                    }
                };
                if let Some(enter) = exited {
                    source.exit_hover(enter);
                }
            }
            _ => {}
        }
    }

    fn end(source: MutableInteractionSource, state: &RefCell<HoverState>) {
        let exited = {
            let mut inner = state.borrow_mut();
            inner.pointers.clear();
            inner.active.take()
        };
        if let Some(enter) = exited {
            source.exit_hover(enter);
        }
    }
}

#[derive(Clone)]
struct InteractionElement<T> {
    interaction_source: MutableInteractionSource,
    tracker: T,
}

impl<T: InteractionTracker> std::fmt::Debug for InteractionElement<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InteractionElement")
            .field("source_id", &self.interaction_source.id())
            .field("tracker", &self.tracker)
            .finish()
    }
}

impl<T: InteractionTracker> PartialEq for InteractionElement<T> {
    fn eq(&self, other: &Self) -> bool {
        self.interaction_source == other.interaction_source && self.tracker == other.tracker
    }
}

impl<T: InteractionTracker> Eq for InteractionElement<T> {}

impl<T: InteractionTracker> Hash for InteractionElement<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tracker.hash(state);
        self.interaction_source.id().hash(state);
    }
}

impl<T: InteractionTracker> ModifierNodeElement for InteractionElement<T> {
    type Node = InteractionNode<T>;

    fn create(&self) -> Self::Node {
        let tracker_state = Rc::new(RefCell::new(T::State::default()));
        InteractionNode {
            interaction_source: self.interaction_source,
            tracker: self.tracker,
            cached_handler: InteractionNode::handler(
                self.interaction_source,
                self.tracker,
                Rc::clone(&tracker_state),
            ),
            tracker_state,
            state: NodeState::new(),
        }
    }

    fn update(&self, node: &mut Self::Node) {
        node.update(self.interaction_source, self.tracker);
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::POINTER_INPUT
    }
}

struct InteractionNode<T: InteractionTracker> {
    interaction_source: MutableInteractionSource,
    tracker: T,
    tracker_state: Rc<RefCell<T::State>>,
    cached_handler: Rc<dyn Fn(PointerEvent)>,
    state: NodeState,
}

impl<T: InteractionTracker> InteractionNode<T> {
    fn update(&mut self, interaction_source: MutableInteractionSource, tracker: T) {
        if self.interaction_source == interaction_source && self.tracker == tracker {
            return;
        }
        self.end_active();
        self.interaction_source = interaction_source;
        self.tracker = tracker;
        self.cached_handler =
            Self::handler(interaction_source, tracker, Rc::clone(&self.tracker_state));
    }

    fn end_active(&self) {
        T::end(self.interaction_source, &self.tracker_state);
    }

    fn handler(
        interaction_source: MutableInteractionSource,
        tracker: T,
        tracker_state: Rc<RefCell<T::State>>,
    ) -> Rc<dyn Fn(PointerEvent)> {
        Rc::new(move |event: PointerEvent| {
            tracker.handle(interaction_source, &tracker_state, &event);
        })
    }
}

impl<T: InteractionTracker> std::fmt::Debug for InteractionNode<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InteractionNode")
            .field("source_id", &self.interaction_source.id())
            .field("tracker", &self.tracker)
            .finish()
    }
}

impl<T: InteractionTracker> DelegatableNode for InteractionNode<T> {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl<T: InteractionTracker> ModifierNode for InteractionNode<T> {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        context.invalidate(InvalidationKind::PointerInput);
    }

    fn as_pointer_input_node(&self) -> Option<&dyn PointerInputNode> {
        Some(self)
    }

    fn as_pointer_input_node_mut(&mut self) -> Option<&mut dyn PointerInputNode> {
        Some(self)
    }

    fn on_detach(&mut self) {
        self.end_active();
    }
}

impl<T: InteractionTracker> PointerInputNode for InteractionNode<T> {
    fn pointer_input_handler(&self) -> Option<Rc<dyn Fn(PointerEvent)>> {
        Some(Rc::clone(&self.cached_handler))
    }
}

#[cfg(test)]
#[path = "tests/interaction_tests.rs"]
mod tests;
