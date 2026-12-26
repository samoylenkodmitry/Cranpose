use std::{any::Any, rc::Rc};

use cranpose_core::NodeId;
use cranpose_foundation::{
    DelegatableNode, ModifierNode, ModifierNodeElement, NodeCapabilities, NodeState,
    lazy::LazyListState,
};
use cranpose_ui_layout::Axis;

use crate::{
    modifier::{ModifierChainHandle, Point},
    render_state::schedule_modifier_slices_repass,
    scroll::OverscrollEffect,
};

pub(crate) struct TranslatedContentContextNode {
    state: NodeState,
    identity: usize,
    offset_source: TranslatedContentOffsetSource,
    overscroll: OverscrollEffect,
    overscroll_callback_id: Option<u64>,
    node_id: Option<NodeId>,
}

impl TranslatedContentContextNode {
    fn new(
        identity: usize,
        offset_source: TranslatedContentOffsetSource,
        overscroll: OverscrollEffect,
    ) -> Self {
        Self {
            state: NodeState::new(),
            identity,
            offset_source,
            overscroll,
            overscroll_callback_id: None,
            node_id: None,
        }
    }

    // Reads the node of this kind in `chain`, which a scroll container has.
    pub(crate) fn read_from<R>(
        chain: &ModifierChainHandle,
        read: impl Fn(&Self) -> R,
    ) -> Option<R> {
        chain.chain().head_to_tail().find_map(|entry| {
            entry
                .with_node(|node| {
                    let node: &dyn Any = node;
                    node.downcast_ref::<Self>().map(&read)
                })
                .flatten()
        })
    }

    pub(crate) fn is_active(&self) -> bool {
        true
    }

    pub(crate) fn identity(&self) -> usize {
        self.identity
    }

    // Whether the content is a list that comes to rest on whole items, as the
    // pages of a pager do.
    pub(crate) fn rests_on_items(&self) -> bool {
        match &self.offset_source {
            TranslatedContentOffsetSource::LayoutContentOffset => false,
            TranslatedContentOffsetSource::LazyList { state, .. } => {
                state.settle_policy().is_some()
            }
        }
    }

    pub(crate) fn content_offset_reader(&self) -> Option<Rc<dyn Fn() -> Point>> {
        self.offset_source
            .content_offset_reader(self.overscroll.clone())
    }

    fn attach_callback(&mut self) {
        if let Some(node_id) = self.node_id {
            self.overscroll_callback_id =
                Some(self.overscroll.add_invalidate_callback(Box::new(move || {
                    schedule_modifier_slices_repass(node_id);
                })));
        }
    }

    fn detach_callback(&mut self) {
        if let Some(id) = self.overscroll_callback_id.take() {
            self.overscroll.remove_invalidate_callback(id);
        }
    }
}

impl DelegatableNode for TranslatedContentContextNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for TranslatedContentContextNode {
    fn on_attach(&mut self, context: &mut dyn cranpose_foundation::ModifierNodeContext) {
        self.node_id = context.node_id();
        self.attach_callback();
    }

    fn on_detach(&mut self) {
        self.detach_callback();
        self.node_id = None;
    }
}

#[derive(Clone)]
pub(super) enum TranslatedContentOffsetSource {
    LayoutContentOffset,
    LazyList {
        state: LazyListState,
        axis: Axis,
        reverse_scrolling: bool,
    },
}

impl TranslatedContentOffsetSource {
    fn content_offset_reader(&self, overscroll: OverscrollEffect) -> Option<Rc<dyn Fn() -> Point>> {
        match self {
            Self::LayoutContentOffset => None,
            Self::LazyList {
                state,
                axis,
                reverse_scrolling,
            } => Some(Rc::new(lazy_list_content_offset_reader(
                *state,
                *axis,
                *reverse_scrolling,
                overscroll,
            ))),
        }
    }

    fn axis(&self) -> Option<Axis> {
        match self {
            Self::LayoutContentOffset => None,
            Self::LazyList { axis, .. } => Some(*axis),
        }
    }

    fn reverse_scrolling(&self) -> Option<bool> {
        match self {
            Self::LayoutContentOffset => None,
            Self::LazyList {
                reverse_scrolling, ..
            } => Some(*reverse_scrolling),
        }
    }
}

fn lazy_list_content_offset_reader(
    state: LazyListState,
    axis: Axis,
    reverse_scrolling: bool,
    overscroll: OverscrollEffect,
) -> impl Fn() -> Point {
    move || {
        let Some((viewport, main_offset)) = state
            .with_layout_info_non_reactive(|info| {
                (!info.visible_items_info.is_empty())
                    .then_some((info.viewport_size, info.snap_anchor_offset))
            })
            .flatten()
        else {
            return Point::default();
        };
        overscroll.set_dimension(viewport);
        let bounce = if reverse_scrolling {
            -overscroll.offset()
        } else {
            overscroll.offset()
        };
        if axis.is_vertical() {
            Point::new(0.0, main_offset + bounce)
        } else {
            Point::new(main_offset + bounce, 0.0)
        }
    }
}

#[derive(Clone)]
pub(super) struct TranslatedContentContextElement {
    identity: usize,
    offset_source: TranslatedContentOffsetSource,
    overscroll: OverscrollEffect,
}

impl TranslatedContentContextElement {
    pub(super) fn new(
        identity: usize,
        offset_source: TranslatedContentOffsetSource,
        overscroll: OverscrollEffect,
    ) -> Self {
        Self {
            identity,
            offset_source,
            overscroll,
        }
    }
}

impl std::fmt::Debug for TranslatedContentContextElement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let offset_source = match &self.offset_source {
            TranslatedContentOffsetSource::LayoutContentOffset => "layout",
            TranslatedContentOffsetSource::LazyList { .. } => "lazy_list",
        };
        f.debug_struct("TranslatedContentContextElement")
            .field("identity", &self.identity)
            .field("offset_source", &offset_source)
            .finish()
    }
}

impl PartialEq for TranslatedContentContextElement {
    fn eq(&self, other: &Self) -> bool {
        self.identity == other.identity
            && self.overscroll.ptr_eq(&other.overscroll)
            && self.offset_source.axis() == other.offset_source.axis()
            && self.offset_source.reverse_scrolling() == other.offset_source.reverse_scrolling()
    }
}

impl Eq for TranslatedContentContextElement {}

impl std::hash::Hash for TranslatedContentContextElement {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.identity.hash(state);
        self.offset_source.axis().hash(state);
        self.offset_source.reverse_scrolling().hash(state);
    }
}

impl ModifierNodeElement for TranslatedContentContextElement {
    type Node = TranslatedContentContextNode;

    fn create(&self) -> Self::Node {
        TranslatedContentContextNode::new(
            self.identity,
            self.offset_source.clone(),
            self.overscroll.clone(),
        )
    }

    fn update(&self, node: &mut Self::Node) {
        node.identity = self.identity;
        node.offset_source = self.offset_source.clone();
        if !node.overscroll.ptr_eq(&self.overscroll) {
            node.detach_callback();
            node.overscroll = self.overscroll.clone();
            node.attach_callback();
        }
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT
    }
}
