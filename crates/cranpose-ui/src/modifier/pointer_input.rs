use std::{
    any::TypeId,
    cell::{Cell, RefCell},
    collections::VecDeque,
    fmt,
    future::Future,
    hash::{Hash, Hasher},
    pin::Pin,
    rc::Rc,
    sync::Arc,
    task::{Context, Poll, Waker},
};

use cranpose_core::{NodeId, collections::map::HashMap, hash::default};
use cranpose_foundation::{
    DelegatableNode, ModifierNode, ModifierNodeContext, ModifierNodeElement, NodeCapabilities,
    NodeState, PointerInputNode, impl_pointer_input_node,
};
use cranpose_ui_graphics::Size;
use futures_task::{ArcWake, waker};

use super::{Modifier, PointerEvent, inspector_metadata};

impl Modifier {
    /// A suspending gesture handler. It restarts when `key` changes and
    /// otherwise runs on across recomposition, which is what makes a drag
    /// survive the frames it spans.
    ///
    /// Its identity is the declaration — this call, with these keys — not the
    /// node it happens to land on. Two branches of an `if` are two different
    /// gestures even when both pass `()`, and if the slot table hands the
    /// second branch the first one's node, the arriving gesture is the one
    /// that has to run: keeping the departed branch's handler would deliver
    /// its events to code that is no longer on screen.
    #[track_caller]
    pub fn pointer_input<K, F, Fut>(self, key: K, handler: F) -> Self
    where
        K: Hash + 'static,
        F: Fn(PointerInputScope) -> Fut + 'static,
        Fut: Future<Output = ()> + 'static,
    {
        self.push_pointer_input(
            std::panic::Location::caller(),
            KeyToken::new(&key),
            pointer_input_handler(handler),
        )
    }

    #[inline(never)]
    fn push_pointer_input(
        self,
        caller: &'static std::panic::Location<'static>,
        key: KeyToken,
        handler: PointerInputHandler,
    ) -> Self {
        let element =
            PointerInputElement::new(KeyToken::declaration_site(caller), vec![key], handler);
        let key_count = element.key_count();
        let handler_id = element.handler_id();
        self.then(
            Self::with_element(element).with_inspector_metadata(inspector_metadata(
                "pointerInput",
                move |info| {
                    info.add_property("keyCount", key_count.to_string());
                    info.add_property("handlerId", handler_id.to_string());
                },
            )),
        )
    }
}

fn pointer_input_handler<F, Fut>(handler: F) -> PointerInputHandler
where
    F: Fn(PointerInputScope) -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    Rc::new(move |scope| Box::pin(handler(scope)))
}

type PointerInputFuture = Pin<Box<dyn Future<Output = ()>>>;
type PointerInputHandler = Rc<dyn Fn(PointerInputScope) -> PointerInputFuture>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PointerInputTaskOwner {
    App(crate::render_state::AppContextId),
}

pub(crate) struct PointerInputTaskRegistry {
    tasks: RefCell<HashMap<u64, Rc<PointerInputTaskInner>>>,
}

impl PointerInputTaskRegistry {
    pub(crate) fn new() -> Self {
        Self {
            tasks: RefCell::new(HashMap::default()),
        }
    }

    pub(crate) fn insert(&self, task_id: u64, task: Rc<PointerInputTaskInner>) {
        self.tasks.borrow_mut().insert(task_id, task);
    }

    pub(crate) fn remove(&self, task_id: u64) {
        self.tasks.borrow_mut().remove(&task_id);
    }

    pub(crate) fn request_poll(&self, task_id: u64, owner: PointerInputTaskOwner) {
        let task = self.tasks.borrow().get(&task_id).cloned();
        if let Some(task) = task {
            task.request_poll(owner, task_id);
        }
    }
}

#[derive(Clone)]
struct PointerInputElement {
    site: KeyToken,
    keys: Vec<KeyToken>,
    handler: PointerInputHandler,
    handler_id: u64,
}

impl PointerInputElement {
    fn new(site: KeyToken, keys: Vec<KeyToken>, handler: PointerInputHandler) -> Self {
        let handler_id = pointer_handler_identity(&handler);
        Self {
            site,
            keys,
            handler,
            handler_id,
        }
    }

    fn key_count(&self) -> usize {
        self.keys.len()
    }

    fn handler_id(&self) -> u64 {
        self.handler_id
    }
}

fn pointer_handler_identity(handler: &PointerInputHandler) -> u64 {
    Rc::as_ptr(handler) as *const () as usize as u64
}

impl fmt::Debug for PointerInputElement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PointerInputElement")
            .field("site", &self.site)
            .field("keys", &self.keys)
            .field("handler", &Rc::as_ptr(&self.handler))
            .field("handler_id", &self.handler_id)
            .finish()
    }
}

impl PartialEq for PointerInputElement {
    fn eq(&self, other: &Self) -> bool {
        self.site == other.site && self.keys == other.keys
    }
}

impl Eq for PointerInputElement {}

impl Hash for PointerInputElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.site.hash(state);
        self.keys.hash(state);
    }
}

impl ModifierNodeElement for PointerInputElement {
    type Node = SuspendingPointerInputNode;

    fn create(&self) -> Self::Node {
        SuspendingPointerInputNode::new(self.site, self.keys.clone(), Rc::clone(&self.handler))
    }

    fn update(&self, node: &mut Self::Node) {
        node.update(self.site, self.keys.clone(), Rc::clone(&self.handler));
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::POINTER_INPUT
    }
}

/// The scope passed to the handler of `Modifier::pointer_input`. It reports the node's size and
/// opens a scope in which the handler awaits pointer events.
#[derive(Clone)]
pub struct PointerInputScope {
    state: Rc<PointerInputScopeState>,
}

impl PointerInputScope {
    fn new(state: Rc<PointerInputScopeState>) -> Self {
        Self { state }
    }

    /// The size of the layout node this handler is attached to, in the same
    /// local coordinate space as the [`PointerEvent`] positions the scope
    /// delivers (origin at the node's top-left).
    ///
    /// The layout pass publishes the node's resolved size every pass, so this
    /// is current from the first laid-out frame onwards — including before any
    /// pointer event has arrived. It is `0x0` only while the node has never
    /// been laid out.
    pub fn size(&self) -> Size {
        self.state.size.get()
    }

    pub(crate) fn node_id(&self) -> Rc<Cell<Option<NodeId>>> {
        Rc::clone(&self.state.node_id)
    }

    /// Runs `block` with an `AwaitPointerEventScope` and returns its result. The future that
    /// `block` returns awaits pointer events one at a time.
    pub async fn await_pointer_event_scope<R, F, Fut>(&self, block: F) -> R
    where
        F: FnOnce(AwaitPointerEventScope) -> Fut,
        Fut: Future<Output = R>,
    {
        let scope = AwaitPointerEventScope {
            state: Rc::clone(&self.state),
        };
        block(scope).await
    }
}

#[derive(Clone)]
pub struct AwaitPointerEventScope {
    state: Rc<PointerInputScopeState>,
}

impl AwaitPointerEventScope {
    /// The size of the layout node this handler is attached to. See
    /// [`PointerInputScope::size`].
    pub fn size(&self) -> Size {
        self.state.size.get()
    }

    pub async fn await_pointer_event(&self) -> PointerEvent {
        NextPointerEvent {
            state: Rc::clone(&self.state),
        }
        .await
    }
}

struct NextPointerEvent {
    state: Rc<PointerInputScopeState>,
}

impl Future for NextPointerEvent {
    type Output = PointerEvent;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.state.poll_event(cx)
    }
}

struct PointerInputScopeState {
    events: RefCell<VecDeque<PointerEvent>>,
    waiting: RefCell<Option<Waker>>,
    size: Rc<Cell<Size>>,
    node_id: Rc<Cell<Option<NodeId>>>,
}

impl PointerInputScopeState {
    fn new(size: Rc<Cell<Size>>, node_id: Rc<Cell<Option<NodeId>>>) -> Self {
        Self {
            events: RefCell::new(VecDeque::new()),
            waiting: RefCell::new(None),
            size,
            node_id,
        }
    }

    fn push_event(&self, event: PointerEvent) {
        self.events.borrow_mut().push_back(event);
        let waker = {
            let mut waiting = self.waiting.borrow_mut();
            waiting.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn poll_event(&self, cx: &mut Context<'_>) -> Poll<PointerEvent> {
        if let Some(event) = self.events.borrow_mut().pop_front() {
            Poll::Ready(event)
        } else {
            self.waiting.replace(Some(cx.waker().clone()));
            Poll::Pending
        }
    }
}

struct PointerEventDispatcher {
    state: Rc<RefCell<Option<Rc<PointerInputScopeState>>>>,
    handler: Rc<dyn Fn(PointerEvent)>,
}

impl PointerEventDispatcher {
    fn new() -> Self {
        let state = Rc::new(RefCell::new(None::<Rc<PointerInputScopeState>>));
        let state_for_handler = Rc::clone(&state);
        let handler = Rc::new(move |event: PointerEvent| {
            if let Some(inner) = state_for_handler.borrow().as_ref() {
                inner.push_event(event);
            }
        });
        Self { state, handler }
    }

    fn handler(&self) -> Rc<dyn Fn(PointerEvent)> {
        Rc::clone(&self.handler)
    }

    fn set_state(&self, state: Option<Rc<PointerInputScopeState>>) {
        *self.state.borrow_mut() = state;
    }
}

struct PointerInputTask {
    id: u64,
    owner: PointerInputTaskOwner,
    inner: Rc<PointerInputTaskInner>,
}

impl PointerInputTask {
    fn new(future: PointerInputFuture) -> Self {
        let inner = Rc::new(PointerInputTaskInner::new(future));
        let id = Rc::as_ptr(&inner) as usize as u64;
        let owner = crate::render_state::register_pointer_input_task(id, Rc::clone(&inner));
        Self { id, owner, inner }
    }

    fn poll(&self) {
        self.inner.poll(self.owner, self.id);
    }

    fn cancel(self) {
        self.inner.cancel();
        crate::render_state::remove_pointer_input_task(self.owner, self.id);
    }
}

impl Drop for PointerInputTask {
    fn drop(&mut self) {
        self.inner.cancel();
        crate::render_state::remove_pointer_input_task(self.owner, self.id);
    }
}

pub(crate) struct PointerInputTaskInner {
    future: RefCell<Option<PointerInputFuture>>,
    is_polling: Cell<bool>,
    needs_poll: Cell<bool>,
}

impl PointerInputTaskInner {
    fn new(future: PointerInputFuture) -> Self {
        Self {
            future: RefCell::new(Some(future)),
            is_polling: Cell::new(false),
            needs_poll: Cell::new(false),
        }
    }

    fn cancel(&self) {
        self.future.borrow_mut().take();
    }

    fn request_poll(&self, owner: PointerInputTaskOwner, task_id: u64) {
        if self.is_polling.get() {
            self.needs_poll.set(true);
        } else {
            self.poll(owner, task_id);
        }
    }

    fn poll(&self, owner: PointerInputTaskOwner, task_id: u64) {
        if self.is_polling.replace(true) {
            self.needs_poll.set(true);
            return;
        }
        loop {
            self.needs_poll.set(false);
            let waker = waker(Arc::new(PointerInputTaskWaker { task_id, owner }));
            let mut cx = Context::from_waker(&waker);
            let mut future_slot = self.future.borrow_mut();
            if let Some(future) = future_slot.as_mut() {
                let poll_result = future.as_mut().poll(&mut cx);
                if poll_result.is_ready() {
                    future_slot.take();
                }
            }
            if !self.needs_poll.get() {
                break;
            }
        }
        self.is_polling.set(false);
    }
}

struct PointerInputTaskWaker {
    task_id: u64,
    owner: PointerInputTaskOwner,
}

impl ArcWake for PointerInputTaskWaker {
    fn wake_by_ref(arc_self: &Arc<Self>) {
        crate::render_state::request_pointer_input_task_poll(arc_self.owner, arc_self.task_id);
    }
}

pub(crate) struct SuspendingPointerInputNode {
    site: KeyToken,
    keys: Vec<KeyToken>,
    handler: PointerInputHandler,
    dispatcher: PointerEventDispatcher,
    task: Option<PointerInputTask>,
    layout_size: Rc<Cell<Size>>,
    node_id: Rc<Cell<Option<NodeId>>>,
    state: NodeState,
}

impl SuspendingPointerInputNode {
    fn new(site: KeyToken, keys: Vec<KeyToken>, handler: PointerInputHandler) -> Self {
        Self {
            site,
            keys,
            handler,
            dispatcher: PointerEventDispatcher::new(),
            task: None,
            layout_size: Rc::new(Cell::new(Size {
                width: 0.0,
                height: 0.0,
            })),
            node_id: Rc::new(Cell::new(None)),
            state: NodeState::new(),
        }
    }

    fn update(&mut self, site: KeyToken, keys: Vec<KeyToken>, handler: PointerInputHandler) {
        let should_restart = self.site != site || self.keys != keys;
        self.site = site;
        self.keys = keys;
        self.handler = handler;
        if should_restart {
            self.restart();
        }
    }

    fn restart(&mut self) {
        self.cancel();
        self.start();
    }

    fn start(&mut self) {
        let state = Rc::new(PointerInputScopeState::new(
            Rc::clone(&self.layout_size),
            Rc::clone(&self.node_id),
        ));
        self.dispatcher.set_state(Some(Rc::clone(&state)));
        let scope = PointerInputScope::new(state);
        let future = (self.handler)(scope);
        let task = PointerInputTask::new(future);
        task.poll();
        self.task = Some(task);
    }

    fn cancel(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
        self.dispatcher.set_state(None);
    }
}

impl Drop for SuspendingPointerInputNode {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl ModifierNode for SuspendingPointerInputNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        self.node_id.set(context.node_id());
        self.start();
    }

    fn on_detach(&mut self) {
        self.cancel();
        self.node_id.set(None);
    }

    fn on_reset(&mut self) {}

    impl_pointer_input_node!();
}

impl DelegatableNode for SuspendingPointerInputNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl PointerInputNode for SuspendingPointerInputNode {
    fn pointer_input_handler(&self) -> Option<Rc<dyn Fn(PointerEvent)>> {
        Some(self.dispatcher.handler())
    }

    fn layout_size_sink(&self) -> Option<Rc<Cell<Size>>> {
        Some(Rc::clone(&self.layout_size))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct KeyToken {
    type_id: TypeId,
    hash: u64,
}

impl KeyToken {
    fn declaration_site(site: &'static std::panic::Location<'static>) -> Self {
        Self::new(&(site.file(), site.line(), site.column()))
    }

    fn new<T: Hash + 'static>(value: &T) -> Self {
        let mut hasher = default::new();
        value.hash(&mut hasher);
        Self {
            type_id: TypeId::of::<T>(),
            hash: hasher.finish(),
        }
    }
}
