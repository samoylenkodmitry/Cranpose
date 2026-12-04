use cranpose_core::NodeId;
use cranpose_foundation::{
    DelegatableNode, ModifierNode, ModifierNodeContext, ModifierNodeElement, NodeCapabilities,
    NodeState,
};

use crate::{render_state::schedule_modifier_slices_repass, scroll::ScrollMotionContext};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ScrollGestures {
    Enabled,
    Disabled,
}

pub(crate) struct MotionContextAnimatedNode {
    state: NodeState,
    motion_context: ScrollMotionContext,
    gestures: ScrollGestures,
    invalidation_callback_id: Option<u64>,
    overscroll_callback_id: Option<u64>,
    node_id: Option<NodeId>,
}

impl MotionContextAnimatedNode {
    fn new(motion_context: ScrollMotionContext, gestures: ScrollGestures) -> Self {
        Self {
            state: NodeState::new(),
            motion_context,
            gestures,
            invalidation_callback_id: None,
            overscroll_callback_id: None,
            node_id: None,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.motion_context.is_active()
    }

    pub(crate) fn handles_gestures(&self) -> bool {
        self.gestures == ScrollGestures::Enabled
    }

    fn attach_callbacks(&mut self) {
        if let Some(node_id) = self.node_id {
            self.invalidation_callback_id = Some(self.motion_context.add_invalidate_callback(
                Box::new(move || schedule_modifier_slices_repass(node_id)),
            ));
            self.overscroll_callback_id = Some(
                self.motion_context
                    .overscroll()
                    .add_invalidate_callback(Box::new(move || {
                        crate::schedule_measure_repass(node_id);
                        schedule_modifier_slices_repass(node_id);
                    })),
            );
        }
    }

    fn detach_callbacks(&mut self) {
        if let Some(id) = self.invalidation_callback_id.take() {
            self.motion_context.remove_invalidate_callback(id);
        }
        if let Some(id) = self.overscroll_callback_id.take() {
            self.motion_context
                .overscroll()
                .remove_invalidate_callback(id);
        }
    }
}

impl DelegatableNode for MotionContextAnimatedNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for MotionContextAnimatedNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        self.node_id = context.node_id();
        self.attach_callbacks();
    }

    fn on_detach(&mut self) {
        self.detach_callbacks();
        self.node_id = None;
    }
}

#[derive(Clone)]
pub(super) struct MotionContextAnimatedElement {
    motion_context: ScrollMotionContext,
    gestures: ScrollGestures,
}

impl MotionContextAnimatedElement {
    pub(super) fn new(motion_context: ScrollMotionContext) -> Self {
        Self {
            motion_context,
            gestures: ScrollGestures::Enabled,
        }
    }

    pub(super) fn with_gestures(
        motion_context: ScrollMotionContext,
        gestures: ScrollGestures,
    ) -> Self {
        Self {
            motion_context,
            gestures,
        }
    }
}

impl std::fmt::Debug for MotionContextAnimatedElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MotionContextAnimatedElement").finish()
    }
}

impl PartialEq for MotionContextAnimatedElement {
    fn eq(&self, other: &Self) -> bool {
        self.motion_context.ptr_eq(&other.motion_context) && self.gestures == other.gestures
    }
}

impl Eq for MotionContextAnimatedElement {}

impl std::hash::Hash for MotionContextAnimatedElement {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.motion_context.stable_key().hash(state);
        self.gestures.hash(state);
    }
}

impl ModifierNodeElement for MotionContextAnimatedElement {
    type Node = MotionContextAnimatedNode;

    fn create(&self) -> Self::Node {
        MotionContextAnimatedNode::new(self.motion_context.clone(), self.gestures)
    }

    fn update(&self, node: &mut Self::Node) {
        node.gestures = self.gestures;
        if node.motion_context.ptr_eq(&self.motion_context) {
            return;
        }
        node.detach_callbacks();
        node.motion_context = self.motion_context.clone();
        node.attach_callbacks();
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}
