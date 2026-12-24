//! What a layout box keeps of its node: the node's slices, semantics and
//! kind, and its modifier where inspection is built in, read from the
//! applier when the box is made.

use std::{cell::RefCell, fmt, rc::Rc};

use cranpose_core::{ApplierHandle, MemoryApplier, NodeError, NodeId};
use cranpose_foundation::{SemanticsConfiguration, SemanticsSources};
use cranpose_ui_graphics::ProjectiveTransform;

use super::{SemanticsRole, SemanticsText, borrowed_tree::BorrowedTree};
#[cfg(feature = "inspection")]
use crate::modifier::Modifier;
use crate::{
    modifier::{ModifierNodeSlices, Point, ResolvedModifiers, Size},
    subcompose_layout::SubcomposeLayoutNode,
    widgets::nodes::{LayoutNode, LayoutState},
};

/// Snapshot of the data required to render a layout node.
#[derive(Debug, Clone)]
pub struct LayoutNodeData {
    /// Composable origins retained by an inspection-enabled layout node.
    #[cfg(feature = "inspection")]
    pub source_trace: Rc<[cranpose_core::source_trace::SourceLocation]>,
    /// The modifier of the node, kept where inspection is built in, which
    /// reads it.
    #[cfg(feature = "inspection")]
    pub modifier: Modifier,
    /// Padding, layout properties and offset that the modifier chain resolved to.
    pub resolved_modifiers: ResolvedModifiers,
    /// Draw commands, pointer input handlers, text and graphics layer data collected from the
    /// modifier nodes.
    pub modifier_slices: Rc<ModifierNodeSlices>,
    /// Semantics that the modifier chain reported, if any.
    pub semantics: Option<Rc<SemanticsConfiguration>>,
    /// What kind of node this is.
    pub kind: LayoutNodeKind,
    /// Where the node draws among its siblings: its `Modifier::z_index`
    /// plus the z index its parent placed it with.
    pub z_index: f32,
}

impl LayoutNodeData {
    /// Creates node data from its parts.
    pub fn new(
        resolved_modifiers: ResolvedModifiers,
        modifier_slices: Rc<ModifierNodeSlices>,
        semantics: Option<Rc<SemanticsConfiguration>>,
        kind: LayoutNodeKind,
    ) -> Self {
        Self {
            #[cfg(feature = "inspection")]
            source_trace: Rc::default(),
            #[cfg(feature = "inspection")]
            modifier: Modifier::empty(),
            resolved_modifiers,
            modifier_slices,
            semantics,
            kind,
            z_index: 0.0,
        }
    }

    /// Reads the resolved modifiers, the modifier slices and the semantics
    /// again from node `node_id` of `applier`, and the modifier where
    /// inspection is built in. Data of a node that is neither a layout node
    /// nor a subcompose node stays as it was.
    pub fn refresh(&mut self, applier: &ApplierHandle<MemoryApplier>, node_id: NodeId) {
        let mut tree = BorrowedTree::of(applier);
        let Some(info) = runtime_metadata_for(&mut tree, node_id) else {
            return;
        };
        self.semantics = tree.report(&info.semantics).map(Rc::new);
        #[cfg(feature = "inspection")]
        {
            self.modifier = info.modifier;
        }
        self.resolved_modifiers = info.resolved_modifiers;
        self.modifier_slices = info.modifier_slices;
    }

    /// Semantics the node's live modifier chain reported when the snapshot
    /// was taken.
    pub fn semantics(&self) -> Option<&SemanticsConfiguration> {
        self.semantics.as_deref()
    }

    /// Returns the padding, layout properties and offset that the modifier chain resolved to.
    pub fn resolved_modifiers(&self) -> ResolvedModifiers {
        self.resolved_modifiers
    }

    /// Returns the draw, pointer input, text and graphics layer data collected from the modifier
    /// nodes.
    pub fn modifier_slices(&self) -> &ModifierNodeSlices {
        &self.modifier_slices
    }
}

/// Classification of the node captured inside a [`LayoutBox`](super::LayoutBox).
///
/// Note: Text content is no longer represented as a distinct LayoutNodeKind.
/// Text nodes now use `LayoutNodeKind::Layout` with their content stored in
/// `modifier_slices.text_content()` via TextModifierNode, following Jetpack
/// Compose's pattern where text is a modifier node capability.
#[derive(Clone)]
pub enum LayoutNodeKind {
    /// A node that measures and places its children.
    Layout,
    /// A subcomposition boundary, such as a lazy list or a `SubcomposeLayout`.
    Subcompose,
    /// A non-interactive spacer.
    Spacer,
    /// A button node.
    Button {
        /// Handler that runs when the button is clicked.
        on_click: Rc<RefCell<dyn FnMut()>>,
    },
    /// A node that fits no other kind.
    Unknown,
}

impl fmt::Debug for LayoutNodeKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Layout => f.write_str("Layout"),
            Self::Subcompose => f.write_str("Subcompose"),
            Self::Spacer => f.write_str("Spacer"),
            Self::Button { .. } => f.write_str("Button"),
            Self::Unknown => f.write_str("Unknown"),
        }
    }
}

pub(super) fn apply_parent_transform(
    top_left: Point,
    own_offset: Point,
    parent_transform: Option<ProjectiveTransform>,
) -> Point {
    let shifted = Point {
        x: top_left.x + own_offset.x,
        y: top_left.y + own_offset.y,
    };
    parent_transform.map_or(shifted, |transform| transform.map_point(shifted))
}

pub(super) fn snapshot_node_data(
    tree: &mut BorrowedTree<'_>,
    node_id: NodeId,
    top_left: Point,
    size: Size,
    parent_transform: Option<ProjectiveTransform>,
) -> Result<(LayoutNodeData, Option<ProjectiveTransform>), NodeError> {
    let info = runtime_metadata_for(tree, node_id).unwrap_or_default();
    let semantics = tree.report(&info.semantics).map(Rc::new);
    let kind = layout_kind_from_metadata(node_id, &info);
    let RuntimeNodeMetadata {
        #[cfg(feature = "inspection")]
        modifier,
        resolved_modifiers,
        modifier_slices,
        z_index,
        ..
    } = info;

    let window_transform = modifier_slices.transform_to_window(parent_transform, top_left, size);
    modifier_slices.publish_window_geometry(top_left, window_transform, None, size);

    let data = LayoutNodeData {
        #[cfg(feature = "inspection")]
        source_trace: tree
            .with_node::<LayoutNode, _>(node_id, |node| Rc::clone(&node.source_trace))
            .unwrap_or_default(),
        #[cfg(feature = "inspection")]
        modifier,
        resolved_modifiers,
        modifier_slices,
        semantics,
        kind,
        z_index,
    };
    Ok((data, window_transform))
}

// The slices of node `node_id`, collected again where its modifiers changed.
pub(super) fn fresh_slices(tree: &mut MemoryApplier, node_id: NodeId) -> Rc<ModifierNodeSlices> {
    if let Ok(slices) = tree.with_node::<LayoutNode, _>(node_id, |node| {
        node.update_modifier_slices();
        node.modifier_slices_snapshot()
    }) {
        return slices;
    }
    tree.with_node::<SubcomposeLayoutNode, _>(node_id, |node| {
        node.update_modifier_slices();
        node.modifier_slices_snapshot()
    })
    .unwrap_or_default()
}

struct RuntimeNodeMetadata {
    #[cfg(feature = "inspection")]
    modifier: Modifier,
    resolved_modifiers: ResolvedModifiers,
    modifier_slices: Rc<ModifierNodeSlices>,
    semantics: SemanticsSources,
    role: SemanticsRole,
    // The node's `Modifier::z_index` plus its placement's.
    z_index: f32,
    button_handler: Option<Rc<RefCell<dyn FnMut()>>>,
}

impl Default for RuntimeNodeMetadata {
    fn default() -> Self {
        Self {
            #[cfg(feature = "inspection")]
            modifier: Modifier::empty(),
            resolved_modifiers: ResolvedModifiers::default(),
            modifier_slices: Rc::default(),
            semantics: SemanticsSources::default(),
            role: SemanticsRole::Unknown,
            button_handler: None,
            z_index: 0.0,
        }
    }
}

pub(super) fn role_from_modifier_slices(modifier_slices: &ModifierNodeSlices) -> SemanticsRole {
    modifier_slices
        .annotated_text_owned()
        .map_or(SemanticsRole::Layout, |value| SemanticsRole::Text {
            value: SemanticsText(value),
        })
}

// What node `node_id` of `tree` shows a layout box; `None` for a node
// that is neither a layout node nor a subcompose node.
fn runtime_metadata_for(
    tree: &mut BorrowedTree<'_>,
    node_id: NodeId,
) -> Option<RuntimeNodeMetadata> {
    if let Ok(meta) = tree.with_node::<LayoutNode, _>(node_id, |layout| {
        let resolved_modifiers = layout.resolved_modifiers();
        layout.update_modifier_slices();
        let modifier_slices = layout.modifier_slices_snapshot();
        let role = role_from_modifier_slices(&modifier_slices);
        let z_index = modifier_slices.z_index() + layout.with_layout_state(LayoutState::z_index);
        RuntimeNodeMetadata {
            #[cfg(feature = "inspection")]
            modifier: layout.modifier(),
            resolved_modifiers,
            modifier_slices,
            semantics: layout.semantics_sources(),
            role,
            button_handler: None,
            z_index,
        }
    }) {
        return Some(meta);
    }
    tree.with_node::<SubcomposeLayoutNode, _>(node_id, |node| {
        node.update_modifier_slices();
        let modifier_slices = node.modifier_slices_snapshot();
        let placed = node.layout_parts().layout_state().z_index();
        RuntimeNodeMetadata {
            #[cfg(feature = "inspection")]
            modifier: node.modifier(),
            resolved_modifiers: node.resolved_modifiers(),
            z_index: modifier_slices.z_index() + placed,
            modifier_slices,
            semantics: node.semantics_sources(),
            role: SemanticsRole::Subcompose,
            button_handler: None,
        }
    })
    .ok()
}

fn layout_kind_from_metadata(_node_id: NodeId, info: &RuntimeNodeMetadata) -> LayoutNodeKind {
    match &info.role {
        SemanticsRole::Layout => LayoutNodeKind::Layout,
        SemanticsRole::Subcompose => LayoutNodeKind::Subcompose,
        SemanticsRole::Text { .. } => LayoutNodeKind::Layout,
        SemanticsRole::Spacer => LayoutNodeKind::Spacer,
        SemanticsRole::Button => {
            let handler = info
                .button_handler
                .as_ref()
                .cloned()
                .unwrap_or_else(|| Rc::new(RefCell::new(|| {})));
            LayoutNodeKind::Button { on_click: handler }
        }
        SemanticsRole::Unknown => LayoutNodeKind::Unknown,
    }
}
