use std::any::TypeId;

use crate::{Applier, Node, NodeError, NodeId, memory_applier::EmittedNode};

/// Which recycle path a pooled node came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecycleOrigin {
    /// A node created fresh, or one kept from before the last pass.
    #[default]
    Cold,
    /// A node kept warm from the last pass.
    Warm,
}

/// The node that [`Composer::emit_recyclable_node`](crate::Composer::emit_recyclable_node) hands
/// its `reset`: where it comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecyclableShell {
    /// A bare node that `init` made in a new box.
    Fresh,
    /// A removed node of the same type that the recycle pool kept.
    Pooled,
}

/// A removed node kept in a pool with its old id, so that a later node of the same type can reuse
/// it.
pub struct RecycledNode {
    stable_id: NodeId,
    pub(crate) node: Box<dyn Node>,
    origin: RecycleOrigin,
}

impl RecycledNode {
    /// A removed node as a pool shell: the node cleared where it lies, so it
    /// keeps its box and takes no new one.
    pub(crate) fn new(stable_id: NodeId, mut node: Box<dyn Node>, origin: RecycleOrigin) -> Self {
        node.prepare_for_recycle();
        Self {
            stable_id,
            node,
            origin,
        }
    }

    pub(crate) fn from_shell(
        stable_id: NodeId,
        node: Box<dyn Node>,
        origin: RecycleOrigin,
    ) -> Self {
        Self {
            stable_id,
            node,
            origin,
        }
    }

    /// Returns the id the node had before it was recycled.
    pub fn stable_id(&self) -> NodeId {
        self.stable_id
    }

    /// Returns the pooled node, so that it can be reset before reuse.
    pub fn node_mut(&mut self) -> &mut dyn Node {
        self.node.as_mut()
    }

    /// Splits the shell into its stable id, its node and the recycle path it came from.
    pub fn into_parts(self) -> (NodeId, Box<dyn Node>, RecycleOrigin) {
        (self.stable_id, self.node, self.origin)
    }
}

/// The result of putting a recycled node back into an applier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecycledNodeInsertion {
    /// The id the node has now.
    pub id: NodeId,
    /// Whether the node got its old stable id back.
    pub stable_id_reused: bool,
    /// The error that forced a new id, or `None` if the old id was reused.
    pub fallback_error: Option<NodeError>,
}

impl RecycledNodeInsertion {
    pub(crate) fn reused(stable_id: NodeId) -> Self {
        Self {
            id: stable_id,
            stable_id_reused: true,
            fallback_error: None,
        }
    }

    pub(crate) fn fresh(id: NodeId, fallback_error: Option<NodeError>) -> Self {
        Self {
            id,
            stable_id_reused: false,
            fallback_error,
        }
    }
}

#[cold]
#[inline(never)]
fn once_closure_reentered() -> ! {
    unreachable!()
}

#[inline]
pub(crate) fn take_once<T>(slot: &mut Option<T>) -> T {
    match slot.take() {
        Some(value) => value,
        None => once_closure_reentered(),
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) trait RecyclableEmitDyn<N> {
    fn init(&mut self) -> N;
    fn on_new(&mut self, node: &mut N, shell: RecyclableShell);
    fn on_reuse(&mut self, node: &mut N);
}

#[cfg(target_arch = "wasm32")]
pub(crate) struct RecyclableEmitOps<S, R, Init, OnNew, OnReuse> {
    pub(crate) state: Option<S>,
    pub(crate) init: Option<Init>,
    pub(crate) on_new: Option<OnNew>,
    pub(crate) on_reuse: Option<OnReuse>,
    pub(crate) outcome: Option<R>,
}

#[cfg(target_arch = "wasm32")]
impl<N, S, R, Init, OnNew, OnReuse> RecyclableEmitDyn<N>
    for RecyclableEmitOps<S, R, Init, OnNew, OnReuse>
where
    Init: FnOnce(&mut S) -> N,
    OnNew: FnOnce(S, &mut N, RecyclableShell) -> R,
    OnReuse: FnOnce(S, &mut N) -> R,
{
    fn init(&mut self) -> N {
        let state = self
            .state
            .as_mut()
            .expect("init runs before callback takes state");
        take_once(&mut self.init)(state)
    }

    fn on_new(&mut self, node: &mut N, shell: RecyclableShell) {
        let state = take_once(&mut self.state);
        self.outcome = Some(take_once(&mut self.on_new)(state, node, shell));
    }

    fn on_reuse(&mut self, node: &mut N) {
        let state = take_once(&mut self.state);
        self.outcome = Some(take_once(&mut self.on_reuse)(state, node));
    }
}

trait RecyclableNewDyn<N> {
    fn init(&mut self) -> N;
    fn on_new(&mut self, node: &mut N, shell: RecyclableShell);
}

struct RecyclableNewOps<S, R, Init, OnNew> {
    state: Option<S>,
    init: Option<Init>,
    on_new: Option<OnNew>,
    outcome: Option<R>,
}

impl<N, S, R, Init, OnNew> RecyclableNewDyn<N> for RecyclableNewOps<S, R, Init, OnNew>
where
    Init: FnOnce(&mut S) -> N,
    OnNew: FnOnce(S, &mut N, RecyclableShell) -> R,
{
    fn init(&mut self) -> N {
        let state = self
            .state
            .as_mut()
            .expect("init runs before on_new takes state");
        take_once(&mut self.init)(state)
    }

    fn on_new(&mut self, node: &mut N, shell: RecyclableShell) {
        let state = take_once(&mut self.state);
        self.outcome = Some(take_once(&mut self.on_new)(state, node, shell));
    }
}

#[inline]
pub(crate) fn emit_recyclable_into_applier<N: Node + 'static, S, R>(
    applier: &mut dyn Applier,
    mount_parent: Option<NodeId>,
    state: S,
    init: impl FnOnce(&mut S) -> N,
    on_new: impl FnOnce(S, &mut N, RecyclableShell) -> R,
) -> (EmittedNode, R) {
    if let Some(memory) = applier.as_memory_applier_mut() {
        return memory.emit_recyclable_typed(state, init, on_new, mount_parent);
    }
    let mut ops = RecyclableNewOps {
        state: Some(state),
        init: Some(init),
        on_new: Some(on_new),
        outcome: None,
    };
    let emitted = emit_recyclable_fallback::<N>(applier, &mut ops);
    (emitted, take_once(&mut ops.outcome))
}

#[cold]
#[inline(never)]
fn emit_recyclable_fallback<N: Node + 'static>(
    applier: &mut dyn Applier,
    ops: &mut dyn RecyclableNewDyn<N>,
) -> EmittedNode {
    let key = TypeId::of::<N>();
    if let Some(mut recycled) = applier.take_recycled_node(key) {
        if let Some(typed) = recycled.node_mut().as_any_mut().downcast_mut::<N>() {
            ops.on_new(typed, RecyclableShell::Pooled);
            let (stable_id, node, origin) = recycled.into_parts();
            let insertion = applier.insert_recycled_node_or_create(stable_id, node);
            if let Some(error) = insertion.fallback_error.as_ref() {
                log::warn!(
                    target: "cranpose::compose::emit",
                    "discarding stale recycled stable id #{stable_id}: {error}",
                );
            }
            applier.set_recycled_node_origin(insertion.id, origin);
            return EmittedNode {
                id: insertion.id,
                generation: applier.node_generation(insertion.id),
                mounted_under: None,
            };
        }
        log::warn!(
            target: "cranpose::compose::emit",
            "discarding recycled node shell with mismatched type for {}",
            std::any::type_name::<N>(),
        );
    }

    // The box comes first, so `init` can make the node in it.
    let mut node = Box::write(Box::new_uninit(), ops.init());
    applier.record_fresh_recyclable_creation(key);
    ops.on_new(&mut node, RecyclableShell::Fresh);
    let id = applier.create(node);
    EmittedNode {
        id,
        generation: applier.node_generation(id),
        mounted_under: None,
    }
}
