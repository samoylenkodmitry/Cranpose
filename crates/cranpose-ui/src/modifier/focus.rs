use std::{
    cell::{Cell, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
};

use cranpose_core::NodeId;
use cranpose_foundation::{
    DelegatableNode, FocusNode, FocusState, ModifierNode, ModifierNodeContext, ModifierNodeElement,
    NodeCapabilities, NodeState, impl_focus_node,
};
use smallvec::SmallVec;

use super::Modifier;
use crate::{
    focus_dispatch,
    focus_within::{FocusWithinChain, current_focus_within},
    render_state::AppContextId,
};

/// Focus direction for navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FocusDirection {
    /// Enter focus from outside.
    Enter,
    /// Exit focus to outside.
    Exit,
    /// Move to next focusable.
    Next,
    /// Move to previous focusable.
    Previous,
    /// Move up (2D navigation).
    Up,
    /// Move down (2D navigation).
    Down,
    /// Move left (2D navigation).
    Left,
    /// Move right (2D navigation).
    Right,
}

type FocusChangedCallback = Rc<dyn Fn(FocusState)>;

struct FocusTargetShared {
    focus_state: Cell<FocusState>,
    on_focus_changed: RefCell<Option<FocusChangedCallback>>,
    /// The focus observers composed around this target.
    observers: RefCell<Option<FocusWithinChain>>,
}

impl FocusTargetShared {
    fn new(on_focus_changed: Option<FocusChangedCallback>) -> Self {
        Self {
            focus_state: Cell::new(FocusState::Inactive),
            on_focus_changed: RefCell::new(on_focus_changed),
            observers: RefCell::new(None),
        }
    }

    fn set_focus_state(&self, state: FocusState) {
        let old_state = self.focus_state.get();
        if old_state != state {
            self.focus_state.set(state);
            if old_state.is_focused() != state.is_focused() {
                let observers = self.observers.borrow().clone();
                if let Some(observers) = observers {
                    if state.is_focused() {
                        observers.enter();
                    } else {
                        observers.leave();
                    }
                }
            }
            let callback = self.on_focus_changed.borrow().clone();
            if let Some(callback) = callback {
                callback(state);
            }
        }
    }

    /// Moves a focused target's focus from the old observers to the new.
    fn set_observers(&self, observers: Option<FocusWithinChain>) {
        let previous = self.observers.replace(observers.clone());
        if previous == observers || !self.focus_state.get().is_focused() {
            return;
        }
        if let Some(previous) = previous {
            previous.leave();
        }
        if let Some(observers) = observers {
            observers.enter();
        }
    }
}

impl focus_dispatch::FocusTargetHandle for FocusTargetShared {
    fn set_focus_state(&self, state: FocusState) {
        Self::set_focus_state(self, state);
    }
}

pub(super) struct FocusTargetNode {
    state: NodeState,
    shared: Rc<FocusTargetShared>,
    handle: Rc<dyn focus_dispatch::FocusTargetHandle>,
    registered_node_id: Cell<Option<NodeId>>,
}

impl FocusTargetNode {
    pub(super) fn new() -> Self {
        Self::from_callback(None)
    }

    fn from_callback(on_focus_changed: Option<FocusChangedCallback>) -> Self {
        let shared = Rc::new(FocusTargetShared::new(on_focus_changed));
        let handle: Rc<dyn focus_dispatch::FocusTargetHandle> =
            Rc::<FocusTargetShared>::clone(&shared);
        Self {
            state: NodeState::new(),
            shared,
            handle,
            registered_node_id: Cell::new(None),
        }
    }

    pub(super) fn set_focus_state(&self, state: FocusState) {
        self.shared.set_focus_state(state);
    }

    pub(super) fn clear_focus(&self) {
        self.set_focus_state(FocusState::Inactive);
    }

    fn set_callback(&self, callback: Option<FocusChangedCallback>) {
        *self.shared.on_focus_changed.borrow_mut() = callback;
    }
}

impl Default for FocusTargetNode {
    fn default() -> Self {
        Self::new()
    }
}

impl DelegatableNode for FocusTargetNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for FocusTargetNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        if let Some(node_id) = context.node_id() {
            self.registered_node_id.set(Some(node_id));
            focus_dispatch::register_focus_target(node_id, Rc::clone(&self.handle));
        }
    }

    fn on_detach(&mut self) {
        if let Some(node_id) = self.registered_node_id.take() {
            focus_dispatch::unregister_focus_target(node_id, &self.handle);
        }
        self.clear_focus();
    }

    impl_focus_node!();
}

impl FocusNode for FocusTargetNode {
    fn focus_state(&self) -> FocusState {
        self.shared.focus_state.get()
    }

    fn on_focus_changed(&mut self, _context: &mut dyn ModifierNodeContext, state: FocusState) {
        self.set_focus_state(state);
    }
}

#[derive(Clone)]
pub(super) struct FocusTargetElement {
    on_focus_changed: Option<FocusChangedCallback>,
    observers: Option<FocusWithinChain>,
}

impl FocusTargetElement {
    pub(super) fn new() -> Self {
        Self {
            on_focus_changed: None,
            observers: current_focus_within(),
        }
    }

    pub(super) fn with_callback<F>(callback: F) -> Self
    where
        F: Fn(FocusState) + 'static,
    {
        Self {
            on_focus_changed: Some(Rc::new(callback)),
            observers: current_focus_within(),
        }
    }
}

impl Default for FocusTargetElement {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for FocusTargetElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusTargetElement")
            .field("has_callback", &self.on_focus_changed.is_some())
            .finish()
    }
}

impl PartialEq for FocusTargetElement {
    fn eq(&self, other: &Self) -> bool {
        self.on_focus_changed.is_some() == other.on_focus_changed.is_some()
            && self.observers == other.observers
    }
}

impl Hash for FocusTargetElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "focus_target".hash(state);
        self.on_focus_changed.is_some().hash(state);
    }
}

impl ModifierNodeElement for FocusTargetElement {
    type Node = FocusTargetNode;

    fn create(&self) -> Self::Node {
        let node = FocusTargetNode::from_callback(self.on_focus_changed.clone());
        node.shared.set_observers(self.observers.clone());
        node
    }

    fn update(&self, node: &mut Self::Node) {
        node.set_callback(self.on_focus_changed.clone());
        node.shared.set_observers(self.observers.clone());
    }

    fn inspector_name(&self) -> &'static str {
        "focusTarget"
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::FOCUS
    }

    fn always_update(&self) -> bool {
        true
    }
}

/// Why [`FocusRequester::request_focus`] could not move focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusRequestError {
    /// The requester has never been attached to a node via
    /// [`Modifier::focus_requester`](super::Modifier::focus_requester), or the
    /// node it was attached to has since left composition.
    NotAttached,
    /// The requester's node is attached, but nothing on it — no
    /// [`Modifier::focus_target`](super::Modifier::focus_target), no
    /// [`Modifier::on_focus_changed`](super::Modifier::on_focus_changed), no
    /// text field — is registered to receive focus.
    NoFocusTarget,
}

impl std::fmt::Display for FocusRequestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotAttached => {
                write!(f, "FocusRequester is not attached to a node in composition")
            }
            Self::NoFocusTarget => write!(
                f,
                "FocusRequester's node has no focus target to move focus onto"
            ),
        }
    }
}

impl std::error::Error for FocusRequestError {}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FocusRequesterBinding {
    app_context: AppContextId,
    node_id: NodeId,
}

/// A handle an app holds to move focus onto a node imperatively.
///
/// `remember` one, hang it on a node with
/// [`Modifier::focus_requester`](super::Modifier::focus_requester) next to a
/// [`Modifier::focus_target`](super::Modifier::focus_target) (or
/// [`Modifier::on_focus_changed`](super::Modifier::on_focus_changed)), and
/// call [`request_focus`](Self::request_focus) — from a click handler, an
/// effect that runs once a screen appears, wherever the app decides focus
/// should move.
///
/// ```ignore
/// let requester = remember(FocusRequester::new).with(Clone::clone);
/// // ... in the composition:
/// Modifier::empty().focus_requester(&requester).focus_target()
/// // ... later, imperatively:
/// requester.request_focus().ok();
/// ```
#[derive(Clone, Default)]
pub struct FocusRequester {
    // The nodes that carry the requester, in the order they came. A content
    // that composes anew under another key brings its node before the old one
    // leaves.
    bindings: Rc<RefCell<SmallVec<[FocusRequesterBinding; 1]>>>,
}

impl FocusRequester {
    /// Creates a requester that no node uses yet. [`Self::request_focus`] fails with
    /// `FocusRequestError::NotAttached` until a `focus_requester` modifier attaches it.
    pub fn new() -> Self {
        Self::default()
    }

    /// Moves focus onto the node this requester is attached to.
    ///
    /// See [`FocusRequestError`] for the two predictable ways this can fail
    /// instead of moving focus.
    pub fn request_focus(&self) -> Result<(), FocusRequestError> {
        // The request runs callbacks of the app, which may bind other nodes.
        let bindings = self.bindings.borrow().clone();
        let mut failure = FocusRequestError::NotAttached;
        for binding in bindings {
            match focus_dispatch::request_focus_for(binding.app_context, binding.node_id) {
                Some(true) => return Ok(()),
                Some(false) => failure = FocusRequestError::NoFocusTarget,
                None => {}
            }
        }
        Err(failure)
    }

    /// The node this requester is attached to, if attached: of several, the
    /// one it was attached to first.
    pub fn node_id(&self) -> Option<NodeId> {
        self.bindings
            .borrow()
            .first()
            .map(|binding| binding.node_id)
    }

    fn bind(&self, binding: FocusRequesterBinding) {
        self.bindings.borrow_mut().push(binding);
    }

    fn unbind(&self, binding: FocusRequesterBinding) {
        let mut bindings = self.bindings.borrow_mut();
        if let Some(at) = bindings.iter().position(|held| *held == binding) {
            bindings.remove(at);
        }
    }

    fn binding_here(node_id: Option<NodeId>) -> Option<FocusRequesterBinding> {
        Some(FocusRequesterBinding {
            app_context: crate::render_state::current_app_context_id_opt()?,
            node_id: node_id?,
        })
    }
}

impl std::fmt::Debug for FocusRequester {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusRequester")
            .field("node_id", &self.node_id())
            .finish()
    }
}

pub(crate) struct FocusRequesterNode {
    state: NodeState,
    requester: FocusRequester,
    bound: Option<FocusRequesterBinding>,
}

impl FocusRequesterNode {
    pub(crate) fn new(requester: FocusRequester) -> Self {
        Self {
            state: NodeState::new(),
            requester,
            bound: None,
        }
    }
}

impl DelegatableNode for FocusRequesterNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for FocusRequesterNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        self.bound = FocusRequester::binding_here(context.node_id());
        if let Some(bound) = self.bound {
            self.requester.bind(bound);
        }
    }

    fn on_detach(&mut self) {
        if let Some(bound) = self.bound.take() {
            self.requester.unbind(bound);
        }
    }
}

#[derive(Clone)]
pub(crate) struct FocusRequesterElement {
    requester: FocusRequester,
}

impl FocusRequesterElement {
    pub(crate) fn new(requester: FocusRequester) -> Self {
        Self { requester }
    }
}

impl std::fmt::Debug for FocusRequesterElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FocusRequesterElement")
    }
}

impl PartialEq for FocusRequesterElement {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.requester.bindings, &other.requester.bindings)
    }
}

impl Eq for FocusRequesterElement {}

impl Hash for FocusRequesterElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Rc::as_ptr(&self.requester.bindings).hash(state);
    }
}

impl ModifierNodeElement for FocusRequesterElement {
    type Node = FocusRequesterNode;

    fn create(&self) -> Self::Node {
        FocusRequesterNode::new(self.requester.clone())
    }

    fn update(&self, node: &mut Self::Node) {
        if Rc::ptr_eq(&node.requester.bindings, &self.requester.bindings) {
            return;
        }
        let left = std::mem::replace(&mut node.requester, self.requester.clone());
        if let Some(bound) = node.bound {
            left.unbind(bound);
            node.requester.bind(bound);
        }
    }

    fn inspector_name(&self) -> &'static str {
        "focusRequester"
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::NONE
    }
}

impl Modifier {
    /// Makes this component focusable.
    ///
    /// This adds a focus target node that can receive focus and participate
    /// in focus traversal. The component will be included in tab order and
    /// can be focused programmatically.
    pub fn focus_target(self) -> Self {
        let element = FocusTargetElement::new();
        let modifier = Self::from_dyn_element(super::modifier_element(element));
        self.then(modifier)
    }

    /// Makes this component focusable with a callback for focus changes.
    ///
    /// The callback is invoked whenever the focus state changes, allowing
    /// components to react to gaining or losing focus.
    pub fn on_focus_changed<F>(self, callback: F) -> Self
    where
        F: Fn(FocusState) + 'static,
    {
        let element = FocusTargetElement::with_callback(callback);
        let modifier = Self::from_dyn_element(super::modifier_element(element));
        self.then(modifier)
    }

    /// Binds a [`FocusRequester`] to this node, so an app can move focus onto
    /// it imperatively with [`FocusRequester::request_focus`].
    ///
    /// Pair it with [`focus_target`](Self::focus_target) (or
    /// [`on_focus_changed`](Self::on_focus_changed)) on the same node —
    /// `request_focus` moves whichever focus targets are attached there.
    pub fn focus_requester(self, requester: &FocusRequester) -> Self {
        let element = FocusRequesterElement::new(requester.clone());
        let modifier = Self::from_dyn_element(super::modifier_element(element));
        self.then(modifier)
    }
}

// What a group remembers so that entering it again lands where focus left it.
pub(crate) struct FocusRestorer {
    fallback: RefCell<Option<FocusRequester>>,
    saved: Cell<Option<NodeId>>,
}

impl FocusRestorer {
    pub(crate) fn save(&self, child: NodeId) {
        self.saved.set(Some(child));
    }

    // The child that had focus when it last left the group, else the
    // fallback's node.
    pub(crate) fn restored(&self) -> impl Iterator<Item = NodeId> {
        let fallback = self
            .fallback
            .borrow()
            .as_ref()
            .and_then(FocusRequester::node_id);
        self.saved.get().into_iter().chain(fallback)
    }
}

pub(crate) struct FocusGroupNode {
    state: NodeState,
    restorer: Option<Rc<FocusRestorer>>,
    registered_node_id: Option<NodeId>,
}

impl DelegatableNode for FocusGroupNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for FocusGroupNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        if let Some(node_id) = context.node_id() {
            self.registered_node_id = Some(node_id);
            focus_dispatch::register_focus_group(node_id, self.restorer.clone());
        }
    }

    fn on_detach(&mut self) {
        if let Some(node_id) = self.registered_node_id.take() {
            focus_dispatch::unregister_focus_group(node_id);
        }
    }
}

#[derive(Clone)]
enum GroupKind {
    Plain,
    // A restoring group, with the requester whose node takes focus when no
    // child had it yet.
    Restorer(Option<FocusRequester>),
}

#[derive(Clone)]
pub(super) struct FocusGroupElement {
    kind: GroupKind,
}

impl FocusGroupElement {
    fn restores(&self) -> bool {
        matches!(self.kind, GroupKind::Restorer(_))
    }
}

impl std::fmt::Debug for FocusGroupElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FocusGroupElement")
            .field("restores", &self.restores())
            .finish()
    }
}

impl PartialEq for FocusGroupElement {
    fn eq(&self, other: &Self) -> bool {
        self.restores() == other.restores()
    }
}

impl Hash for FocusGroupElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        "focus_group".hash(state);
        self.restores().hash(state);
    }
}

impl ModifierNodeElement for FocusGroupElement {
    type Node = FocusGroupNode;

    fn create(&self) -> Self::Node {
        FocusGroupNode {
            state: NodeState::new(),
            restorer: match &self.kind {
                GroupKind::Plain => None,
                GroupKind::Restorer(fallback) => Some(Rc::new(FocusRestorer {
                    fallback: RefCell::new(fallback.clone()),
                    saved: Cell::new(None),
                })),
            },
            registered_node_id: None,
        }
    }

    fn update(&self, node: &mut Self::Node) {
        if let (Some(restorer), GroupKind::Restorer(fallback)) = (&node.restorer, &self.kind) {
            restorer.fallback.replace(fallback.clone());
        }
    }

    fn inspector_name(&self) -> &'static str {
        if self.restores() {
            "focusRestorer"
        } else {
            "focusGroup"
        }
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::NONE
    }

    fn always_update(&self) -> bool {
        true
    }
}

impl Modifier {
    /// Makes this node a focus group, as Compose's `Modifier.focusGroup()`:
    /// an arrow key from a target inside the group moves to the nearest
    /// target inside it, and leaves the group only when there is none that
    /// way.
    pub fn focus_group(self) -> Self {
        self.then(Self::from_dyn_element(super::modifier_element(
            FocusGroupElement {
                kind: GroupKind::Plain,
            },
        )))
    }

    /// Makes this node a [`focus_group`](Self::focus_group) that gives focus
    /// back to the child that had it last when an arrow key enters the group
    /// again, as Compose's `Modifier.focusRestorer(fallback)`. A row of
    /// cards keeps its place this way while focus visits other rows.
    ///
    /// The first time, or when that child is gone, focus goes to the node
    /// `fallback` is attached to; with `None`, to the target the key itself
    /// reaches.
    pub fn focus_restorer(self, fallback: Option<FocusRequester>) -> Self {
        self.then(Self::from_dyn_element(super::modifier_element(
            FocusGroupElement {
                kind: GroupKind::Restorer(fallback),
            },
        )))
    }
}

#[cfg(test)]
#[path = "tests/focus_tests.rs"]
mod tests;
