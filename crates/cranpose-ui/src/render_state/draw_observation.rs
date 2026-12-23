//! Which draw read which state: a draw scope's reads, observed while it
//! records, schedule the redraw of its node when the state changes.

use std::hash::{Hash, Hasher};

use cranpose_core::{NodeId, RuntimeHandle, SnapshotStateObserver, current_runtime_handle};

use super::{
    request_render_invalidation, require_current_app_context, schedule_draw_repass,
    schedule_draw_repass_for_app_context, schedule_layer_property_repass_for_app_context,
    schedule_layer_property_repass_in_context, with_draw_observer,
};

pub(crate) fn schedule_layer_property_repass(node_id: NodeId) {
    let context = require_current_app_context("render state access");
    schedule_layer_property_repass_in_context(&context, node_id);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DrawObservationScope {
    node_id: NodeId,
    modifier_index: usize,
    command_index: usize,
    kind: DrawObservationKind,
}

// The node alone: the observer then finds every scope of a node in one lookup
// once the node leaves. A node holds a few.
impl Hash for DrawObservationScope {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.node_id.hash(state);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DrawObservationKind {
    Content,
    LayerProperties,
}

impl DrawObservationScope {
    pub(crate) fn new(node_id: NodeId, modifier_index: usize, command_index: usize) -> Self {
        Self {
            node_id,
            modifier_index,
            command_index,
            kind: DrawObservationKind::Content,
        }
    }

    pub(crate) fn layer_properties(node_id: NodeId, modifier_index: usize) -> Self {
        Self {
            node_id,
            modifier_index,
            command_index: 0,
            kind: DrawObservationKind::LayerProperties,
        }
    }
}

// A change a draw read reaches the context's own `runtime`, which wakes for
// it: the thread's current runtime may be another shell's. A context made
// without a runtime takes the thread's current one.
pub(super) fn new_draw_observer(runtime: Option<RuntimeHandle>) -> SnapshotStateObserver {
    let observer = SnapshotStateObserver::new(move |callback| match &runtime {
        Some(runtime) => runtime.enqueue_shared_ui_task(callback),
        None => match current_runtime_handle() {
            Some(runtime) => runtime.enqueue_shared_ui_task(callback),
            None => callback(),
        },
    });
    observer.start();
    observer
}

struct CurrentDrawNodeGuard {
    previous: Option<NodeId>,
}

impl Drop for CurrentDrawNodeGuard {
    fn drop(&mut self) {
        crate::thread_state::cells(|cells| cells.current_draw_node.set(self.previous));
    }
}

pub(crate) fn observe_draw_reads<R>(scope: DrawObservationScope, block: impl FnOnce() -> R) -> R {
    let context = require_current_app_context("draw observer access");
    let context_id = context.id;
    let _guard = CurrentDrawNodeGuard {
        previous: crate::thread_state::cells(|cells| {
            cells.current_draw_node.replace(Some(scope.node_id))
        }),
    };
    context.draw_observer.observe_reads(
        scope,
        move |scope| match scope.kind {
            DrawObservationKind::Content => {
                schedule_draw_repass_for_app_context(context_id, scope.node_id);
            }
            DrawObservationKind::LayerProperties => {
                schedule_layer_property_repass_for_app_context(context_id, scope.node_id);
            }
        },
        block,
    )
}

/// The draw-phase animation contract: a draw closure that advances its own
/// spring or clock (a Cell no observation can see) must schedule the next
/// frame's re-record of ITS OWN node — a bare render invalidation only
/// re-presents the retained scene, which would freeze the animation
/// mid-flight. Callable only from inside a recording draw closure; anywhere
/// else it degrades to a plain frame request.
pub fn request_current_draw_redraw() {
    if let Some(node_id) = crate::thread_state::cells(|cells| cells.current_draw_node.get()) {
        schedule_draw_repass(node_id);
    }
    request_render_invalidation();
}

/// Removes the draw observations of `nodes`.
pub fn clear_draw_observations(nodes: impl IntoIterator<Item = NodeId>) {
    with_draw_observer(|observer| {
        for node_id in nodes {
            observer.clear_like(&DrawObservationScope::new(node_id, 0, 0), |scope| {
                scope.node_id == node_id
            });
        }
    });
}

/// Removes the draw observations of the nodes `retire` picks among all: the
/// caller cannot name them.
pub fn retire_draw_observations(retire: impl Fn(NodeId) -> bool) {
    with_draw_observer(|observer| {
        observer.clear_if(|scope| {
            scope
                .downcast_ref::<DrawObservationScope>()
                .is_some_and(|scope| retire(scope.node_id))
        });
    });
}
