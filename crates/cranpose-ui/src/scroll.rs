//! Scroll state and node implementation for cranpose.
//!
//! This module provides the core scrolling components:
//! - `ScrollState`: Holds scroll position and provides scroll control methods
//! - `ScrollNode`: Layout modifier that applies scroll offset to content
//! - `ScrollElement`: Element for creating ScrollNode instances
//!
//! The actual `Modifier.horizontal_scroll()` and `Modifier.vertical_scroll()`
//! extension methods are defined in `modifier/scroll.rs`.

use std::{
    cell::{Cell, OnceCell, RefCell},
    hash::{Hash, Hasher},
    rc::{Rc, Weak},
};

use cranpose_core::{MutableState, NodeId, RuntimeCell, collections::map::HashMap};
use cranpose_foundation::{
    Constraints, DelegatableNode, LayoutModifierNode, Measurable, ModifierNode,
    ModifierNodeContext, ModifierNodeElement, NodeCapabilities, NodeState, RunningScroll, ScrollId,
    ScrollStop, SettlePolicy,
};
use cranpose_ui_graphics::Size;
use cranpose_ui_layout::{Axis, LayoutModifierMeasureResult};

use crate::held_scroll::{HeldScroll, ScrollGoal};

mod overscroll;
pub(crate) use overscroll::OverscrollEffect;

type InvalidationCallbackMap = HashMap<u64, Rc<dyn Fn()>>;

pub(super) struct InvalidationCallbacks {
    callbacks: RefCell<Rc<InvalidationCallbackMap>>,
    next_id: Cell<u64>,
}

impl InvalidationCallbacks {
    fn new() -> Self {
        Self {
            callbacks: RefCell::new(Rc::new(HashMap::default())),
            next_id: Cell::new(1),
        }
    }

    fn add(&self, callback: Rc<dyn Fn()>) -> u64 {
        let id = self.next_id.get();
        self.next_id.set(id.saturating_add(1));
        let displaced = {
            let mut callbacks = self.callbacks.borrow_mut();
            Rc::make_mut(&mut callbacks).insert(id, callback)
        };
        drop(displaced);
        id
    }

    fn remove(&self, id: u64) {
        let removed = {
            let mut callbacks = self.callbacks.borrow_mut();
            Rc::make_mut(&mut callbacks).remove(&id)
        };
        drop(removed);
    }

    fn snapshot(&self) -> Rc<InvalidationCallbackMap> {
        Rc::clone(&self.callbacks.borrow())
    }
}

/// State object for scroll position tracking.
///
/// Holds the current scroll offset and provides methods to programmatically
/// control scrolling. Can be created with `rememberScrollState()`.
///
/// This is a pure scroll model - it does NOT store ephemeral gesture/pointer state.
/// Gesture state is managed locally in the scroll modifier.
#[derive(Clone, Copy)]
pub struct ScrollState {
    value: MutableState<f32>,
    extents: MutableState<ScrollExtents>,
    in_progress: MutableState<bool>,
    inner: RuntimeCell<ScrollStateInner>,
}

// What the last measure pass found along the scroll.
#[derive(Clone, Copy, Default, PartialEq)]
struct ScrollExtents {
    max_offset: f32,
    viewport: f32,
    reverse_scrolling: bool,
}

pub(crate) struct ScrollStateInner {
    invalidate_callbacks: InvalidationCallbacks,
    pending_invalidation: Cell<bool>,
    settle_policy: RefCell<Option<SettlePolicy>>,
    // The fling, settle or animation that moves the content now.
    running_scroll: RefCell<RunningScroll>,
    // Whether a drag, a fling or a settle of the scroll modifier moves the
    // content. An animation that the app started counts as a running scroll.
    gesture_scrolling: Cell<bool>,
    held_scroll: HeldScroll,
}

/// A scroll position and the extents it is measured against, read together.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollMetrics {
    /// How far the content has travelled, in logical pixels.
    pub offset: f32,
    /// The furthest it can travel. Zero when the content fits.
    pub max_offset: f32,
    /// How much of the content is on screen.
    pub viewport_extent: f32,
    /// Whether the content starts at the bottom or the right edge, as in a
    /// reversed container and in a row of a right-to-left layout.
    pub reverse_scrolling: bool,
}

impl ScrollMetrics {
    /// The whole scrollable content along the main axis.
    pub fn content_extent(self) -> f32 {
        self.viewport_extent + self.max_offset
    }

    /// How far through the scroll the content is, in `0..=1`.
    pub fn progress(self) -> f32 {
        if self.max_offset <= 0.0 {
            0.0
        } else {
            (self.offset / self.max_offset).clamp(0.0, 1.0)
        }
    }

    /// The thumb an indicator of this scroll should draw, given how short its
    /// thumb may get, or `None` when the content fits.
    pub fn thumb(
        self,
        bounds: crate::scrollbar::ThumbBounds,
    ) -> Option<crate::scrollbar::ThumbGeometry> {
        let before = if self.reverse_scrolling {
            self.max_offset - self.offset
        } else {
            self.offset
        };
        crate::scrollbar::thumb_geometry(
            self.content_extent(),
            self.viewport_extent,
            before,
            bounds,
        )
    }
}

impl PartialEq for ScrollState {
    fn eq(&self, other: &Self) -> bool {
        self.inner == other.inner
    }
}

impl ScrollState {
    /// Creates a new ScrollState with the given initial scroll position.
    pub fn new(initial: f32) -> Self {
        let runtime = cranpose_core::current_runtime_handle()
            .expect("ScrollState::new requires an active runtime");
        Self {
            value: MutableState::with_runtime(initial, runtime.clone()),
            extents: MutableState::with_runtime(ScrollExtents::default(), runtime.clone()),
            in_progress: MutableState::with_runtime(false, runtime.clone()),
            inner: RuntimeCell::with_runtime(
                ScrollStateInner {
                    invalidate_callbacks: InvalidationCallbacks::new(),
                    pending_invalidation: Cell::new(false),
                    settle_policy: RefCell::new(None),
                    running_scroll: RefCell::new(RunningScroll::default()),
                    gesture_scrolling: Cell::new(false),
                    held_scroll: HeldScroll::default(),
                },
                runtime,
            ),
        }
    }

    fn inner(&self) -> Rc<ScrollStateInner> {
        self.inner.get()
    }

    /// Installs (or clears) the settle policy consulted when interactions end.
    pub fn set_settle_policy(&self, policy: Option<SettlePolicy>) {
        *self.inner().settle_policy.borrow_mut() = policy;
    }

    /// The currently installed settle policy, if any.
    pub fn settle_policy(&self) -> Option<SettlePolicy> {
        self.inner
            .try_with(|inner| inner.settle_policy.borrow().clone())
            .flatten()
    }

    /// Whether a drag, a fling, a settle or a scroll animation moves the
    /// content now: Compose's `isScrollInProgress`. A composable that reads it
    /// recomposes when a scroll starts and when it ends.
    pub fn is_scroll_in_progress(&self) -> bool {
        self.in_progress.try_value_subscribed().unwrap_or(false)
    }

    pub(crate) fn set_scroll_in_progress(&self, active: bool) {
        if let Some(inner) = self.inner.try_get() {
            inner.gesture_scrolling.set(active);
        }
        self.refresh_scroll_in_progress();
    }

    fn refresh_scroll_in_progress(&self) {
        let Some(inner) = self.inner.try_get() else {
            return;
        };
        let moving = inner.gesture_scrolling.get() || inner.running_scroll.borrow().is_running();
        if self
            .in_progress
            .try_get_non_reactive()
            .is_some_and(|current| current != moving)
        {
            self.in_progress.set(moving);
        }
    }

    /// Get the unique ID of this ScrollState
    pub fn id(&self) -> u64 {
        let mut hasher = cranpose_core::hash::default::new();
        self.inner.hash(&mut hasher);
        hasher.finish()
    }

    /// Gets the current scroll position in pixels (reactive - triggers recomposition).
    ///
    /// Use this in Composable functions when you want UI to update on scroll.
    /// Example: `Text("Scroll position: ${scrollState.value()}")`
    pub fn value(&self) -> f32 {
        self.value.value()
    }

    /// Gets the current scroll position in pixels (non-reactive).
    ///
    /// Use this in layout/measure phase to avoid triggering recomposition.
    /// This is called internally by ScrollNode::measure().
    pub fn value_non_reactive(&self) -> f32 {
        self.value.get_non_reactive()
    }

    /// The scroll position, or `None` once the slot that held this state was
    /// released. A saver reads it when the scroller leaves the composition.
    pub fn try_value(&self) -> Option<f32> {
        self.value.try_value()
    }

    pub(crate) fn try_value_non_reactive(&self) -> Option<f32> {
        self.value.try_get_non_reactive()
    }

    pub(crate) fn try_value_subscribed(&self) -> Option<f32> {
        self.value.try_value_subscribed()
    }

    fn extents(&self) -> ScrollExtents {
        self.extents.try_value_subscribed().unwrap_or_default()
    }

    /// The furthest the content can scroll: Compose's `maxValue`. A composable
    /// or a draw that reads it runs again when a measure changes it.
    pub fn max_value(&self) -> f32 {
        self.extents().max_offset
    }

    // For the gestures and the jumps, which only clamp to it.
    pub(crate) fn max_value_non_reactive(&self) -> f32 {
        self.extents
            .try_get_non_reactive()
            .unwrap_or_default()
            .max_offset
    }

    /// Scrolls by the given delta, clamping to valid range [0, max_value].
    /// Returns the actual amount scrolled. As in Compose, the content moves
    /// once the deltas add up to half a device pixel or reach an end.
    pub fn dispatch_raw_delta(&self, delta: f32) -> f32 {
        let (Some(current), Some(inner)) =
            (self.value.try_get_non_reactive(), self.inner.try_get())
        else {
            return 0.0;
        };
        let max_value = self.max_value_non_reactive();
        let from = current + inner.held_scroll.delta();
        let new_value = (from + delta).clamp(0.0, max_value);
        let goal = ScrollGoal::of(new_value, (0.0, max_value));

        if inner.held_scroll.moves(new_value - current, goal) {
            self.value.set(new_value);

            self.invalidate();
        }

        new_value - from
    }

    /// The main-axis extent of the scroll viewport, as the last measure pass
    /// resolved it: Compose's `viewportSize`. Observed as [`Self::max_value`].
    pub fn viewport_extent(&self) -> f32 {
        self.extents().viewport
    }

    /// The whole scrollable content along the main axis.
    pub fn content_extent(&self) -> f32 {
        let extents = self.extents();
        extents.viewport + extents.max_offset
    }

    /// Everything an indicator needs about this scroll, read together so it
    /// cannot mix a position from one frame with an extent from another.
    ///
    /// Read it in a draw, which then runs again as the content scrolls, or in
    /// a gesture. A composable that reads it recomposes on every frame of a
    /// scroll.
    pub fn metrics(&self) -> ScrollMetrics {
        let extents = self.extents();
        ScrollMetrics {
            offset: self.value(),
            max_offset: extents.max_offset,
            viewport_extent: extents.viewport,
            reverse_scrolling: extents.reverse_scrolling,
        }
    }

    // How far the content stands before `value`, or `None` once the slot that
    // held this state was released.
    pub(crate) fn way_to(&self, value: f32) -> Option<f32> {
        let current = self.value.try_get_non_reactive()?;
        let held = self.inner.try_with(|inner| inner.held_scroll.delta())?;
        Some(value - current - held)
    }

    pub(crate) fn half_pixel(&self) -> f32 {
        self.inner
            .try_with(|inner| inner.held_scroll.half_pixel())
            .unwrap_or(0.0)
    }

    fn set_density(&self, density: f32) {
        if let Some(inner) = self.inner.try_get() {
            inner.held_scroll.set_density(density);
        }
    }

    // A write tells every reader, and most measures find the extents of the
    // one before.
    fn set_extents(&self, extents: ScrollExtents) {
        if self
            .extents
            .try_get_non_reactive()
            .is_some_and(|current| current != extents)
        {
            self.extents.set(extents);
        }
    }

    /// Scrolls to the given position immediately. It stops a running fling,
    /// settle or animation first, as Compose's `scrollTo` does.
    pub fn scroll_to(&self, position: f32) {
        self.stop_scroll_animation();
        let clamped = position.clamp(0.0, self.max_value_non_reactive());

        if let Some(inner) = self.inner.try_get() {
            inner.held_scroll.clear();
        }
        let held = self.value.try_get_non_reactive();
        if held.is_some_and(|held| held.to_bits() == clamped.to_bits()) {
            return;
        }
        self.value.set(clamped);

        self.invalidate();
    }

    /// Scrolls to `value` with a spring, clamped to `0..=max_value`:
    /// Compose's `ScrollState.animateScrollTo`. A fling that runs now stops.
    /// A drag, a fling, [`Self::scroll_to`] or another animation that starts
    /// later stops the animation where it is.
    pub fn animate_scroll_to(&self, value: f32) {
        let target = value.clamp(0.0, self.max_value_non_reactive());
        crate::widgets::animate_scroll::animate_scroll_state_to(*self, target);
    }

    /// Scrolls by `value` pixels with a spring, positive toward the end:
    /// Compose's `ScrollState.animateScrollBy`. It stops at the start or
    /// the end of the content. Starting and stopping work as for
    /// [`Self::animate_scroll_to`].
    pub fn animate_scroll_by(&self, value: f32) {
        self.animate_scroll_to(self.value_non_reactive() + value);
    }

    // Makes the motion that `stop` stops the running scroll. The motion that
    // ran before stops.
    pub(crate) fn start_scroll_animation(&self, stop: impl Into<ScrollStop>) -> Option<ScrollId> {
        let inner = self.inner.try_get()?;
        let (id, previous) = inner.running_scroll.borrow_mut().start(stop);
        if let Some(previous) = previous {
            previous.run();
        }
        self.refresh_scroll_in_progress();
        Some(id)
    }

    // Forgets the running scroll `id` once it ended, while the state lives.
    // The content then goes the rest of its way, however short.
    pub(crate) fn end_scroll_animation(&self, id: ScrollId) {
        if let Some(inner) = self.inner.try_get() {
            inner.running_scroll.borrow_mut().end(id);
            if let Some(rest) = inner.held_scroll.take_rest() {
                self.value.set(self.value_non_reactive() + rest);
                self.invalidate();
            }
        }
        self.refresh_scroll_in_progress();
    }

    // Stops the running scroll and returns whether one ran.
    pub(crate) fn stop_scroll_animation(&self) -> bool {
        let Some(inner) = self.inner.try_get() else {
            return false;
        };
        let running = inner.running_scroll.borrow_mut().take();
        let stopped = running.map(ScrollStop::run).is_some();
        self.refresh_scroll_in_progress();
        stopped
    }

    pub(crate) fn add_invalidate_callback(&self, callback: Box<dyn Fn()>) -> Option<u64> {
        let inner = self.inner.try_get()?;
        let callback = app_owned_invalidation_callback(callback);
        let id = inner.invalidate_callbacks.add(Rc::clone(&callback));
        if inner.pending_invalidation.replace(false) {
            callback();
        }
        Some(id)
    }

    pub(crate) fn remove_invalidate_callback(&self, id: u64) {
        if let Some(inner) = self.inner.try_get() {
            inner.invalidate_callbacks.remove(id);
        }
    }

    fn invalidate(&self) {
        let Some(inner) = self.inner.try_get() else {
            return;
        };
        let callbacks = inner.invalidate_callbacks.snapshot();
        if callbacks.is_empty() {
            inner.pending_invalidation.set(true);
            return;
        }
        for callback in callbacks.values() {
            callback();
        }
    }
}

pub(super) fn app_owned_invalidation_callback(callback: Box<dyn Fn()>) -> Rc<dyn Fn()> {
    let Some(owner) = crate::render_state::current_app_context() else {
        return Rc::from(callback);
    };
    let owner = Rc::downgrade(&owner);
    Rc::new(move || {
        if let Some(owner) = owner.upgrade() {
            owner.enter(&callback);
        }
    })
}

#[derive(Clone)]
pub(crate) struct ScrollMotionContext {
    inner: Rc<ScrollMotionContextInner>,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum ScrollMotionContextKey {
    ScrollState {
        state_id: u64,
        axis: Axis,
        reverse_scrolling: bool,
    },
    LazyList {
        state_identity: usize,
        axis: Axis,
        reverse_scrolling: bool,
    },
    Draggable {
        state_identity: usize,
        axis: Axis,
    },
}

struct ScrollMotionContextInner {
    active: Cell<bool>,
    /// Told when `active` changes: the scrolled state's
    /// `is_scroll_in_progress` follows it.
    activity_observer: OnceCell<Box<dyn Fn(bool)>>,
    transient_active: Cell<bool>,
    generation: Cell<u64>,
    invalidate_callbacks: InvalidationCallbacks,
    pending_invalidation: Cell<bool>,
    overscroll: OverscrollEffect,
}

pub(crate) struct ScrollMotionContextStore {
    contexts: RefCell<HashMap<ScrollMotionContextKey, Weak<ScrollMotionContextInner>>>,
}

impl ScrollMotionContextStore {
    pub(crate) fn new() -> Self {
        Self {
            contexts: RefCell::new(HashMap::default()),
        }
    }

    fn context_for_key(&self, key: ScrollMotionContextKey) -> ScrollMotionContext {
        let mut contexts = self.contexts.borrow_mut();
        if let Some(inner) = contexts.get(&key).and_then(Weak::upgrade) {
            return ScrollMotionContext { inner };
        }

        let context = ScrollMotionContext::new();
        contexts.insert(key, Rc::downgrade(&context.inner));
        contexts.retain(|_, weak| weak.strong_count() > 0);
        context
    }

    pub(crate) fn clear_transient_after_frame(&self) {
        let mut first: Option<Rc<ScrollMotionContextInner>> = None;
        let mut rest: Vec<Rc<ScrollMotionContextInner>> = Vec::new();
        {
            let mut contexts = self.contexts.borrow_mut();
            contexts.retain(|_, weak| match weak.upgrade() {
                Some(inner) => {
                    if inner.transient_active.get() {
                        if first.is_none() {
                            first = Some(inner);
                        } else {
                            rest.push(inner);
                        }
                    }
                    true
                }
                None => false,
            });
        }
        if let Some(inner) = first {
            ScrollMotionContext { inner }.clear_transient_after_frame();
        }
        for inner in rest {
            ScrollMotionContext { inner }.clear_transient_after_frame();
        }
    }
}

pub(crate) fn scroll_motion_context_for_key(key: ScrollMotionContextKey) -> ScrollMotionContext {
    crate::render_state::with_scroll_motion_context_store(|store| store.context_for_key(key))
}

impl ScrollMotionContext {
    pub(crate) fn new() -> Self {
        Self {
            inner: Rc::new(ScrollMotionContextInner {
                active: Cell::new(false),
                activity_observer: OnceCell::new(),
                transient_active: Cell::new(false),
                generation: Cell::new(0),
                invalidate_callbacks: InvalidationCallbacks::new(),
                pending_invalidation: Cell::new(false),
                overscroll: OverscrollEffect::new(),
            }),
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.inner.active.get() || self.inner.transient_active.get()
    }

    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    pub(crate) fn stable_key(&self) -> usize {
        Rc::as_ptr(&self.inner) as usize
    }

    pub(crate) fn overscroll(&self) -> OverscrollEffect {
        self.inner.overscroll.clone()
    }

    /// Installs the observer `make` builds unless one is installed: a context
    /// belongs to one scroll state, so its first observer stays right.
    pub(crate) fn observe_activity(&self, make: impl FnOnce() -> Box<dyn Fn(bool)>) {
        self.inner.activity_observer.get_or_init(make);
    }

    pub(crate) fn set_active(&self, active: bool) {
        let was_active = self.is_active();
        if self.inner.active.replace(active) != active
            && let Some(observer) = self.inner.activity_observer.get()
        {
            observer(active);
        }
        if !active {
            self.inner.transient_active.set(false);
        }
        if was_active != self.is_active() {
            self.bump_generation();
            self.invalidate();
        }
    }

    pub(crate) fn activate_for_current_frame(&self) {
        let was_active = self.is_active();
        self.inner.transient_active.set(true);
        self.bump_generation();
        if !was_active {
            self.invalidate();
        }
    }

    pub(crate) fn add_invalidate_callback(&self, callback: Box<dyn Fn()>) -> u64 {
        let callback = app_owned_invalidation_callback(callback);
        let id = self.inner.invalidate_callbacks.add(Rc::clone(&callback));
        if self.inner.pending_invalidation.replace(false) {
            callback();
        }
        id
    }

    pub(crate) fn remove_invalidate_callback(&self, id: u64) {
        self.inner.invalidate_callbacks.remove(id);
    }

    fn bump_generation(&self) -> u64 {
        let next = self.inner.generation.get().wrapping_add(1);
        self.inner.generation.set(next);
        next
    }

    fn clear_transient_after_frame(&self) {
        let was_active = self.is_active();
        if self.inner.transient_active.replace(false) {
            self.bump_generation();
            if was_active != self.is_active() {
                self.invalidate();
            }
        }
    }

    fn invalidate(&self) {
        let callbacks = self.inner.invalidate_callbacks.snapshot();
        if callbacks.is_empty() {
            self.inner.pending_invalidation.set(true);
            return;
        }
        for callback in callbacks.values() {
            callback();
        }
    }
}

/// Element for creating a ScrollNode.
#[derive(Clone)]
pub struct ScrollElement {
    state: ScrollState,
    overscroll: OverscrollEffect,
    axis: Axis,
    reverse_scrolling: bool,
}

impl ScrollElement {
    pub(crate) fn new(
        state: ScrollState,
        overscroll: OverscrollEffect,
        axis: Axis,
        reverse_scrolling: bool,
    ) -> Self {
        Self {
            state,
            overscroll,
            axis,
            reverse_scrolling,
        }
    }
}

impl std::fmt::Debug for ScrollElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollElement")
            .field("axis", &self.axis)
            .field("reverse_scrolling", &self.reverse_scrolling)
            .finish()
    }
}

impl PartialEq for ScrollElement {
    fn eq(&self, other: &Self) -> bool {
        self.state == other.state
            && self.axis == other.axis
            && self.reverse_scrolling == other.reverse_scrolling
    }
}

impl Eq for ScrollElement {}

impl Hash for ScrollElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.state.inner.hash(state);
        self.axis.hash(state);
        self.reverse_scrolling.hash(state);
    }
}

impl ModifierNodeElement for ScrollElement {
    type Node = ScrollNode;

    fn create(&self) -> Self::Node {
        ScrollNode::new(
            self.state,
            self.overscroll.clone(),
            self.axis,
            self.reverse_scrolling,
        )
    }

    fn key(&self) -> Option<u64> {
        let mut hasher = cranpose_core::hash::default::new();
        self.state.id().hash(&mut hasher);
        self.reverse_scrolling.hash(&mut hasher);
        self.axis.hash(&mut hasher);
        Some(hasher.finish())
    }

    fn update(&self, node: &mut Self::Node) {
        let needs_invalidation = node.state != self.state
            || node.axis != self.axis
            || node.reverse_scrolling != self.reverse_scrolling
            || !node.overscroll.ptr_eq(&self.overscroll);

        if needs_invalidation {
            node.state = self.state;
            node.axis = self.axis;
            node.reverse_scrolling = self.reverse_scrolling;
            node.overscroll = self.overscroll.clone();
        }
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}

/// ScrollNode layout modifier that physically moves content based on scroll position.
/// This is the component that actually reads ScrollState and applies the visual offset.
pub struct ScrollNode {
    state: ScrollState,
    overscroll: OverscrollEffect,
    axis: Axis,
    reverse_scrolling: bool,
    node_state: NodeState,
    invalidation_callback_id: Option<u64>,
    overscroll_callback_id: Option<u64>,
    node_id: Option<NodeId>,
}

impl ScrollNode {
    pub(crate) fn new(
        state: ScrollState,
        overscroll: OverscrollEffect,
        axis: Axis,
        reverse_scrolling: bool,
    ) -> Self {
        Self {
            state,
            overscroll,
            axis,
            reverse_scrolling,
            node_state: NodeState::default(),
            invalidation_callback_id: None,
            overscroll_callback_id: None,
            node_id: None,
        }
    }

    /// Returns a reference to the ScrollState.
    pub fn state(&self) -> &ScrollState {
        &self.state
    }

    // The room along `axis` that the content measures in: no end along the
    // scroll, `extent` across it.
    fn along_scroll(&self, axis: Axis, extent: f32) -> f32 {
        if axis == self.axis {
            f32::INFINITY
        } else {
            extent
        }
    }
}

impl DelegatableNode for ScrollNode {
    fn node_state(&self) -> &NodeState {
        &self.node_state
    }
}

impl ModifierNode for ScrollNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        let node_id = context.node_id();
        self.node_id = node_id;

        if let Some(node_id) = node_id {
            self.invalidation_callback_id =
                self.state.add_invalidate_callback(Box::new(move || {
                    crate::render_state::schedule_content_placement(node_id);
                }));
            let callback_id = self.overscroll.add_invalidate_callback(Box::new(move || {
                crate::render_state::schedule_content_placement(node_id);
            }));
            self.overscroll_callback_id = Some(callback_id);
        } else {
            log::debug!(
                "ScrollNode attached without a NodeId; deferring invalidation registration."
            );
        }

        context.invalidate(cranpose_foundation::InvalidationKind::Layout);
    }

    fn on_detach(&mut self) {
        if let Some(id) = self.invalidation_callback_id.take() {
            self.state.remove_invalidate_callback(id);
        }
        if let Some(id) = self.overscroll_callback_id.take() {
            self.overscroll.remove_invalidate_callback(id);
        }
    }

    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for ScrollNode {
    fn measure(
        &self,
        context: &mut dyn ModifierNodeContext,
        measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> LayoutModifierMeasureResult {
        self.state.set_density(context.density());
        // The content keeps the incoming minimum and loses only the maximum
        // along the scroll, as Compose's `ScrollingLayoutNode` measures it
        // with `constraints.copy(maxHeight = Infinity)`: under
        // `fill_max_size()` it is at least as tall as the viewport.
        let scroll_constraints = if self.axis.is_vertical() {
            Constraints {
                max_height: f32::INFINITY,
                ..constraints
            }
        } else {
            Constraints {
                max_width: f32::INFINITY,
                ..constraints
            }
        };

        let placeable = measurable.measure(scroll_constraints);

        let width = placeable.width().min(constraints.max_width);
        let height = placeable.height().min(constraints.max_height);

        let max_scroll = if self.axis.is_vertical() {
            (placeable.height() - height).max(0.0)
                + crate::caret_reveal::room_past_end(self.state.id() as usize)
        } else {
            (placeable.width() - width).max(0.0)
        };

        if (self.axis.is_vertical() && constraints.max_height.is_finite())
            || (!self.axis.is_vertical() && constraints.max_width.is_finite())
        {
            let viewport_extent = if self.axis.is_vertical() {
                height
            } else {
                width
            };
            self.state.set_extents(ScrollExtents {
                max_offset: max_scroll,
                viewport: viewport_extent,
                reverse_scrolling: self.reverse_scrolling,
            });
            self.overscroll.set_dimension(viewport_extent);
        }

        let scroll = self
            .state
            .try_value_non_reactive()
            .unwrap_or(0.0)
            .clamp(0.0, max_scroll);

        let bounce = self.overscroll.offset();
        let abs_scroll = if self.reverse_scrolling {
            scroll - max_scroll - bounce
        } else {
            bounce - scroll
        };

        let (x_offset, y_offset) = if self.axis.is_vertical() {
            (0.0, abs_scroll)
        } else {
            (abs_scroll, 0.0)
        };

        LayoutModifierMeasureResult::new(Size { width, height }, x_offset, y_offset)
    }

    fn min_intrinsic_width(&self, measurable: &dyn Measurable, height: f32, _density: f32) -> f32 {
        measurable.min_intrinsic_width(self.along_scroll(Axis::Vertical, height))
    }

    fn max_intrinsic_width(&self, measurable: &dyn Measurable, height: f32, _density: f32) -> f32 {
        measurable.max_intrinsic_width(self.along_scroll(Axis::Vertical, height))
    }

    fn min_intrinsic_height(&self, measurable: &dyn Measurable, width: f32, _density: f32) -> f32 {
        measurable.min_intrinsic_height(self.along_scroll(Axis::Horizontal, width))
    }

    fn max_intrinsic_height(&self, measurable: &dyn Measurable, width: f32, _density: f32) -> f32 {
        measurable.max_intrinsic_height(self.along_scroll(Axis::Horizontal, width))
    }
}

/// Creates a remembered ScrollState.
///
/// This is a convenience function for use in composable functions.
#[macro_export]
macro_rules! rememberScrollState {
    ($initial:expr) => {
        cranpose_core::remember(|| $crate::scroll::ScrollState::new($initial))
            .with(|state| state.clone())
    };
    () => {
        rememberScrollState!(0.0)
    };
}

#[cfg(test)]
#[path = "tests/scroll_tests.rs"]
pub(crate) mod tests;
