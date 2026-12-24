mod borrowed_tree;
mod bottom_up;
mod cache_query;
mod chain_state;
mod coordinator_chain;
mod coordinator_node;
/// Re-exports of the alignment, arrangement and measurable types that layout policies use.
pub mod core;
mod direct_chain;
pub(crate) mod flex_box;
mod for_parent;
mod frame_layout_arena;
pub(crate) mod grid;
mod keep_measurement;
mod layout_child_measurable;
mod layout_child_measure_state;
mod layout_node_data;
mod layout_runtime_state;
mod layout_tree_build;
mod live_layout_node;
mod measure_telemetry;
mod modifier_chain_measure;
mod node_semantics;
mod placed_children;
mod placed_root_measurements;
/// Measure policies behind the built-in layout widgets such as `Box`, `Row` and `Column`.
pub mod policies;
mod reveal;
mod semantics_details;
mod semantics_labels;
mod semantics_tree;
mod semantics_update;
mod subcompose_measure;
mod unplaced_nodes;

use std::{cell::RefCell, mem::size_of, rc::Rc};

pub(crate) use borrowed_tree::BorrowedTree;
use cache_query::CacheQuery;
use cranpose_core::{
    Applier, ApplierHandle, MemoryApplier, Node, NodeError, NodeId, RuntimeHandle,
};
use cranpose_foundation::{
    InvalidationKind, ModifierNodeContext, SemanticsConfiguration, SemanticsReach,
    SemanticsWidgetRole,
};
use cranpose_ui_layout::{AlignmentLines, Constraints, Measurables, MeasurePolicy};
pub(crate) use frame_layout_arena::FrameLayoutArena;
use frame_layout_arena::VecPools;
use keep_measurement::KeptNode;
pub(crate) use layout_child_measure_state::LayoutChildMeasureState;
use layout_child_measure_state::{ChildPass, DeferredParentDataDrop, inherited_alignment_lines};
use layout_node_data::role_from_modifier_slices;
pub(crate) use layout_runtime_state::LayoutRuntimeState;
use layout_tree_build::build_layout_tree;
use live_layout_node::{LiveLayoutNode, live_layout_node};
use placed_children::PlacedChildren;
pub use semantics_tree::{
    SemanticsAction, SemanticsCallback, SemanticsNode, SemanticsPlacement, SemanticsRole,
    SemanticsText, SemanticsTree,
};
use semantics_tree::{modal_takes_space, top_modal_path};
use unplaced_nodes::record_unplaced_nodes;
use web_time::Instant;

#[cfg(test)]
use self::core::{HorizontalAlignment, VerticalAlignment};
use self::{
    coordinator_chain::CoordinatorFrame,
    measure_telemetry::{
        LayoutStages, NodeMeasureTelemetry, layout_measure_telemetry_threshold_ms,
        log_layout_measure_telemetry,
    },
    semantics_update::{build_semantics_tree_from_live_nodes, semantics_placement},
};
pub use self::{
    layout_node_data::{LayoutNodeData, LayoutNodeKind},
    layout_tree_build::build_layout_tree_from_applier,
    node_semantics::node_semantics_from_applier,
    reveal::can_skip_scroll_reveal_from_applier,
    semantics_details::SemanticsDetails,
    semantics_update::{build_semantics_tree_from_applier, update_semantics_tree_from_applier},
};
use crate::{
    modifier::{ModifierNodeSlicesDebugStats, Point, Rect as GeometryRect, Size},
    render_state::AppContext,
    subcompose_layout::SubcomposeLayoutNode,
    widgets::nodes::{IntrinsicKind, LayoutNode, LayoutParts, LayoutState},
};

#[derive(Clone, Copy, Default)]
pub(crate) struct LayoutNodeContext {
    invalidations: u8,
    update_requested: bool,
    density: f32,
}

impl LayoutNodeContext {
    pub(crate) const LAYOUT_BIT: u8 = 1 << 0;
    pub(crate) const DRAW_BIT: u8 = 1 << 1;
    pub(crate) const SEMANTICS_BIT: u8 = 1 << 2;
    pub(crate) const POINTER_INPUT_BIT: u8 = 1 << 3;
    pub(crate) const FOCUS_BIT: u8 = 1 << 4;

    #[inline]
    pub(crate) fn new(density: f32) -> Self {
        Self {
            density,
            ..Self::default()
        }
    }

    #[inline]
    pub(crate) fn invalidations(self) -> u8 {
        self.invalidations
    }
}

impl ModifierNodeContext for LayoutNodeContext {
    #[inline]
    fn invalidate(&mut self, kind: InvalidationKind) {
        self.invalidations |= match kind {
            InvalidationKind::Layout => Self::LAYOUT_BIT,
            InvalidationKind::Draw => Self::DRAW_BIT,
            InvalidationKind::Semantics => Self::SEMANTICS_BIT,
            InvalidationKind::PointerInput => Self::POINTER_INPUT_BIT,
            InvalidationKind::Focus => Self::FOCUS_BIT,
        };
    }

    fn request_update(&mut self) {
        self.update_requested = true;
    }

    fn density(&self) -> f32 {
        self.density
    }
}

#[doc(hidden)]
pub fn invalidate_all_layout_caches() {
    crate::render_state::invalidate_layout_cache_epoch();
}

pub(crate) use self::subcompose_measure::{SubcomposeChainPlan, SubcomposeMeasureStart};

#[derive(Clone, Copy, PartialEq)]
struct ModifierChainInputs {
    density: crate::density::Density,
    window_root: bool,
    offset: Point,
    uses_chain: bool,
}

/// Counts and heap sizes of the layout and semantics data that one measure pass retains, for memory
/// diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LayoutAllocationDebugStats {
    /// Number of `LayoutBox` nodes in the tree.
    pub layout_box_count: usize,
    /// Total number of child entries across all layout boxes.
    pub layout_box_child_count: usize,
    /// Total allocated capacity of the child vectors across all layout boxes.
    pub layout_box_child_capacity: usize,
    /// Heap bytes allocated for the child vectors of all layout boxes.
    pub layout_box_heap_bytes: usize,
    /// Number of modifier slice snapshots, one per layout box.
    pub modifier_slice_count: usize,
    /// Heap bytes held by all modifier slice snapshots.
    pub modifier_slice_heap_bytes: usize,
    /// Number of draw commands collected from modifier nodes.
    pub modifier_draw_command_count: usize,
    /// Allocated capacity of the draw command lists.
    pub modifier_draw_command_capacity: usize,
    /// Number of pointer input handlers collected from modifier nodes.
    pub modifier_pointer_input_count: usize,
    /// Allocated capacity of the pointer input handler lists.
    pub modifier_pointer_input_capacity: usize,
    /// Number of layout boxes that carry text content.
    pub modifier_text_content_count: usize,
    /// Number of layout boxes that carry a text style.
    pub modifier_text_style_count: usize,
    /// Number of layout boxes that carry text layout options.
    pub modifier_text_layout_options_count: usize,
    /// Number of layout boxes that carry a prepared text layout.
    pub modifier_prepared_text_layout_count: usize,
    /// Number of layout boxes that carry a graphics layer.
    pub modifier_graphics_layer_count: usize,
    /// Number of layout boxes that carry a graphics layer resolver.
    pub modifier_graphics_layer_resolver_count: usize,
    /// Number of nodes in the semantics tree.
    pub semantics_node_count: usize,
    /// Total number of actions across all semantics nodes.
    pub semantics_action_count: usize,
    /// Total allocated capacity of the action vectors across all semantics nodes.
    pub semantics_action_capacity: usize,
    /// Total number of child entries across all semantics nodes.
    pub semantics_child_count: usize,
    /// Total allocated capacity of the child vectors across all semantics nodes.
    pub semantics_child_capacity: usize,
    /// Number of semantics nodes that have a content description.
    pub semantics_description_count: usize,
    /// Allocated bytes of all content description strings.
    pub semantics_description_bytes: usize,
    /// Heap bytes held by the semantics tree: actions, children, details and descriptions.
    pub semantics_heap_bytes: usize,
}

impl LayoutAllocationDebugStats {
    fn add_modifier_slice(&mut self, stats: ModifierNodeSlicesDebugStats) {
        self.modifier_slice_count += 1;
        self.modifier_slice_heap_bytes += stats.heap_bytes;
        self.modifier_draw_command_count += stats.draw_command_count;
        self.modifier_draw_command_capacity += stats.draw_command_capacity;
        self.modifier_pointer_input_count += stats.pointer_input_count;
        self.modifier_pointer_input_capacity += stats.pointer_input_capacity;
        self.modifier_text_content_count += usize::from(stats.has_text_content);
        self.modifier_text_style_count += usize::from(stats.has_text_style);
        self.modifier_text_layout_options_count += usize::from(stats.has_text_layout_options);
        self.modifier_prepared_text_layout_count += usize::from(stats.has_prepared_text_layout);
        self.modifier_graphics_layer_count += usize::from(stats.has_graphics_layer);
        self.modifier_graphics_layer_resolver_count +=
            usize::from(stats.has_graphics_layer_resolver);
    }
}

/// Result of running layout for a Compose tree.
#[derive(Debug, Clone)]
pub struct LayoutTree {
    root: LayoutBox,
}

impl LayoutTree {
    /// Wraps `root` as a layout tree.
    pub fn new(root: LayoutBox) -> Self {
        Self { root }
    }

    /// Returns the root layout box.
    pub fn root(&self) -> &LayoutBox {
        &self.root
    }

    /// Returns the root layout box for in-place changes.
    pub fn root_mut(&mut self) -> &mut LayoutBox {
        &mut self.root
    }

    /// Consumes the tree and returns its root layout box.
    pub fn into_root(self) -> LayoutBox {
        self.root
    }

    /// Counts the allocations that the layout boxes of this tree retain.
    pub fn debug_allocation_stats(&self) -> LayoutAllocationDebugStats {
        let mut stats = LayoutAllocationDebugStats::default();
        record_layout_box_allocation_stats(&self.root, &mut stats);
        stats
    }
}

/// Layout information for a single node.
#[derive(Debug, Clone)]
pub struct LayoutBox {
    /// Id of the runtime node this box describes.
    pub node_id: NodeId,
    /// Incarnation of the runtime node captured with these layout bounds.
    pub node_generation: u32,
    /// Position and size of the node in root coordinates, in logical pixels, including placement
    /// offsets and ancestor graphics-layer transforms.
    pub rect: GeometryRect,
    /// Content offset for scroll/inner transforms (applies to children, NOT this node's position)
    pub content_offset: Point,
    /// Modifier, semantics and kind data captured with the node.
    pub node_data: LayoutNodeData,
    /// Layout boxes of the node's placed children.
    pub children: Vec<Self>,
}

impl LayoutBox {
    /// Creates a layout box with node generation zero.
    pub fn new(
        node_id: NodeId,
        rect: GeometryRect,
        content_offset: Point,
        node_data: LayoutNodeData,
        children: Vec<Self>,
    ) -> Self {
        Self {
            node_id,
            node_generation: 0,
            rect,
            content_offset,
            node_data,
            children,
        }
    }
}

/// Extension trait that equips a hosted [`MemoryApplier`] with layout computation.
pub trait LayoutEngine {
    /// Measures the tree under `root` within `max_size` and returns its layout tree.
    fn compute_layout(&self, root: NodeId, max_size: Size) -> Result<LayoutTree, NodeError>;
}

impl LayoutEngine for ApplierHandle<MemoryApplier> {
    fn compute_layout(&self, root: NodeId, max_size: Size) -> Result<LayoutTree, NodeError> {
        let measurements = measure_layout(self, root, max_size)?;
        measurements
            .into_layout_tree()
            .ok_or(NodeError::MissingContext {
                id: root,
                reason: "layout tree was not requested",
            })
    }
}

/// Result of running the measure pass for a Compose layout tree.
#[derive(Debug, Clone)]
pub struct LayoutMeasurements {
    root: MeasuredNode,
    // Boxed: a frame that builds neither tree moves a few words, not the
    // hundreds of bytes the trees take inline.
    semantics: Option<Box<SemanticsTree>>,
    layout_tree: Option<Box<LayoutTree>>,
}

impl LayoutMeasurements {
    fn new(
        root: MeasuredNode,
        semantics: Option<SemanticsTree>,
        layout_tree: Option<LayoutTree>,
    ) -> Self {
        Self {
            root,
            semantics: semantics.map(Box::new),
            layout_tree: layout_tree.map(Box::new),
        }
    }

    /// Returns the measured size of the root node.
    pub fn root_size(&self) -> Size {
        self.root.size
    }

    /// Returns the semantics tree, or `None` if the measure options left it out.
    pub fn semantics_tree(&self) -> Option<&SemanticsTree> {
        self.semantics.as_deref()
    }

    /// Counts the allocations that the layout tree and the semantics tree retain.
    pub fn debug_allocation_stats(&self) -> LayoutAllocationDebugStats {
        let mut stats = self
            .layout_tree
            .as_deref()
            .map_or_default(LayoutTree::debug_allocation_stats);
        if let Some(semantics) = &self.semantics {
            record_semantics_allocation_stats(semantics.root(), &mut stats);
        }
        stats
    }

    /// Consumes the measurements and returns the built [`LayoutTree`], if requested.
    pub fn into_layout_tree(self) -> Option<LayoutTree> {
        self.layout_tree.map(|tree| *tree)
    }

    /// Returns a cloned [`LayoutTree`] for rendering/debug consumers, if requested.
    pub fn layout_tree(&self) -> Option<LayoutTree> {
        self.layout_tree.as_deref().cloned()
    }
}

/// Builds a semantics tree from an existing [`LayoutTree`].
///
/// This is useful for consumers that need semantics on demand without forcing
/// every layout pass to eagerly allocate a full [`SemanticsTree`].
pub fn build_semantics_tree_from_layout_tree(layout_tree: &LayoutTree) -> SemanticsTree {
    let mut scratch = None;
    SemanticsTree::new(semantics_tree::build_semantics_node_from_layout_box(
        layout_tree.root(),
        Point::default(),
        &mut scratch,
    ))
}

/// Whether any box placed under `root` has area, as
/// [`build_layout_tree_from_applier`] would place it: the walk stops at the
/// first such box and reads no node's modifiers or semantics.
pub fn has_placed_content(applier: &mut MemoryApplier, root: NodeId) -> Result<bool, NodeError> {
    walk_placed_boxes(applier, root, &mut |_| std::ops::ControlFlow::Break(()))
}

/// The far right and bottom edges of the boxes with area placed under `root`,
/// measured from the root's origin as [`build_layout_tree_from_applier`]
/// places them, reading no node's modifiers or semantics. `None` while
/// nothing under `root` has area.
pub fn placed_content_extent(
    applier: &mut MemoryApplier,
    root: NodeId,
) -> Result<Option<Size>, NodeError> {
    let mut extent: Option<Size> = None;
    walk_placed_boxes(applier, root, &mut |rect| {
        let (right, bottom) = (rect.x + rect.width, rect.y + rect.height);
        extent = Some(extent.map_or_else(
            || Size::new(right, bottom),
            |extent| Size::new(extent.width.max(right), extent.height.max(bottom)),
        ));
        std::ops::ControlFlow::Continue(())
    })?;
    Ok(extent)
}

/// Hands `visit` every box with area placed under `root`, the root left out,
/// at the rect [`build_layout_tree_from_applier`] gives it, skipping a window
/// root's subtree and an unplaced node's, until `visit` breaks. Answers
/// whether it did.
fn walk_placed_boxes(
    applier: &MemoryApplier,
    root: NodeId,
    visit: &mut dyn FnMut(GeometryRect) -> std::ops::ControlFlow<()>,
) -> Result<bool, NodeError> {
    let mut pending: Vec<(NodeId, Point)> = Vec::new();
    let Some(root_node) = live_layout_node(applier, root) else {
        return Ok(false);
    };
    let state = root_node.state();
    if state.is_placed() {
        let offset = state.content_offset();
        root_node.for_each_child(|child| pending.push((child, offset)));
    }
    while let Some((node_id, origin)) = pending.pop() {
        let rect = live_layout_node(applier, node_id).and_then(|node| {
            if node.is_window_root() {
                return None;
            }
            let state = node.state();
            if !state.is_placed() {
                return None;
            }
            let (rect, content) = semantics_placement(&state, Some(origin));
            node.for_each_child(|child| pending.push((child, content)));
            Some(rect)
        });
        if let Some(rect) = rect
            && rect.width > 0.0
            && rect.height > 0.0
            && visit(rect).is_break()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Places the root at the origin, the one placement no parent makes, and
/// names what the pass left unplaced.
fn finish_placement(applier: &MemoryApplier, root: NodeId, context: &AppContext) {
    if let Some(node) = live_layout_node(applier, root) {
        node.place_root(context);
    }
    if let Some(pass) = context.placement_pass().with_unplaced_nodes() {
        record_unplaced_nodes(applier, pass, context);
    }
}

/// The modal the semantics tree of `root` would be rooted at, found without
/// building the tree: the topmost placed, visible modal that takes space,
/// or `None` when no modal is open. Unlike a tree update, it leaves the
/// nodes' semantics dirty flags alone.
pub fn top_modal_from_applier(
    applier: &ApplierHandle<MemoryApplier>,
    root: NodeId,
) -> Result<Option<NodeId>, NodeError> {
    // One depth-first walk on a shared stack, last child first, with a
    // modal's own step below its children's: the first modal step popped is
    // the modal drawn on top. It runs every frame, so no node's children are
    // copied and each node is looked up once.
    enum Step {
        Enter { node: NodeId, child: bool },
        Modal(NodeId),
    }

    fn push_placed(
        steps: &mut Vec<Step>,
        node: NodeId,
        reach: SemanticsReach,
        live: &LiveLayoutNode<'_>,
    ) {
        if reach.hidden {
            return;
        }
        if reach.is_modal && modal_takes_space(live.state().size()) {
            steps.push(Step::Modal(node));
        }
        live.for_each_child(|node| steps.push(Step::Enter { node, child: true }));
    }

    // A window root under another root stands in a window of its own.
    fn placed_node(
        applier: &MemoryApplier,
        node: NodeId,
        child: bool,
    ) -> Option<LiveLayoutNode<'_>> {
        live_layout_node(applier, node)
            .filter(|live| live.is_placed() && !(child && live.is_window_root()))
    }

    let tree = &mut BorrowedTree::of(applier);
    let mut steps = vec![Step::Enter {
        node: root,
        child: false,
    }];
    while let Some(step) = steps.pop() {
        let (node_id, child) = match step {
            Step::Modal(node) => return Ok(Some(node)),
            Step::Enter { node, child } => (node, child),
        };
        let Some(node) = placed_node(tree, node_id, child) else {
            continue;
        };
        if let Some(reach) = node.known_reach() {
            push_placed(&mut steps, node_id, reach, &node);
            continue;
        }
        let sources = node.semantics_sources();
        let reach = tree.ask_reach(node_id, &sources);
        if let Some(node) = placed_node(tree, node_id, child) {
            push_placed(&mut steps, node_id, reach, &node);
        }
    }
    Ok(None)
}

/// Selects which trees [`measure_layout_with_options`] builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeasureLayoutOptions {
    /// Build the semantics tree.
    pub collect_semantics: bool,
    /// Build the layout tree.
    pub build_layout_tree: bool,
}

impl Default for MeasureLayoutOptions {
    fn default() -> Self {
        Self {
            collect_semantics: true,
            build_layout_tree: true,
        }
    }
}

/// Check if a node or any of its descendants needs measure (selective measure optimization).
/// This can be used by the app shell to skip layout when the tree is clean.
///
/// O(1) check - just looks at root's dirty flag.
/// Works because all mutation paths bubble dirty flags to root via composer commands.
///
/// Returns Result to force caller to handle errors explicitly. No more unwrap_or(true) safety net.
pub fn tree_needs_layout(applier: &mut dyn Applier, root: NodeId) -> Result<bool, NodeError> {
    Ok(applier.get_mut(root)?.layout_dirty())
}

/// Check if the root semantics snapshot is dirty.
///
/// Semantics invalidations bubble to the root the same way layout invalidations do,
/// so a root check is sufficient to determine whether the next layout pass needs to
/// rebuild semantic data even when geometry is otherwise unchanged.
pub fn tree_needs_semantics(applier: &mut dyn Applier, root: NodeId) -> Result<bool, NodeError> {
    Ok(applier.get_mut(root)?.needs_semantics())
}

#[cfg(test)]
pub(crate) fn bubble_layout_dirty(applier: &mut MemoryApplier, node_id: NodeId) {
    cranpose_core::bubble_layout_dirty(applier as &mut dyn Applier, node_id);
}

/// Runs the measure phase for the subtree rooted at `root`.
pub fn measure_layout(
    applier: &ApplierHandle<MemoryApplier>,
    root: NodeId,
    max_size: Size,
) -> Result<LayoutMeasurements, NodeError> {
    measure_layout_with_options(applier, root, max_size, MeasureLayoutOptions::default())
}

/// Runs the measure phase for the subtree rooted at `root` and builds only the trees that `options`
/// select.
pub fn measure_layout_with_options(
    applier: &ApplierHandle<MemoryApplier>,
    root: NodeId,
    max_size: Size,
    options: MeasureLayoutOptions,
) -> Result<LayoutMeasurements, NodeError> {
    let mut stages = LayoutStages::start(layout_measure_telemetry_threshold_ms().is_some());
    let context = crate::render_state::require_current_app_context("a layout pass");
    context.begin_text_layout_pass();
    context.placement_pass().begin();

    let constraints = Constraints {
        min_width: 0.0,
        max_width: max_size.width,
        min_height: 0.0,
        max_height: max_size.height,
    };

    let (needs_remeasure, _needs_semantics, cached_epoch) = {
        let mut borrowed = applier.borrow();
        process_pending_layout_repasses(&context, &mut borrowed, root)?;
        stages.reached();
        match borrowed.with_node::<LayoutNode, _>(root, |node| {
            (
                node.needs_measure() || Node::descendant_needs_measure(node),
                node.needs_semantics(),
                node.cache().epoch(),
            )
        }) {
            Ok(tuple) => tuple,
            Err(NodeError::TypeMismatch { .. }) => {
                let node = borrowed.get_mut(root)?;
                let measure_dirty = node.needs_measure() || node.descendant_needs_measure();
                let semantics_dirty = node.needs_semantics();
                (measure_dirty, semantics_dirty, 0)
            }
            Err(err) => return Err(err),
        }
    };

    let epoch = if needs_remeasure {
        context.next_layout_cache_epoch()
    } else if cached_epoch != 0 {
        cached_epoch
    } else {
        context.current_layout_cache_epoch()
    };
    stages.reached();

    let builder = LayoutBuilder::new_with_epoch(applier.clone(), epoch, &context);
    stages.reached();

    let measured = builder
        .state
        .measure_root(root, normalize_constraints(constraints))?;
    stages.reached();

    let (layout_tree, semantics) =
        finish_placement_and_outputs(applier, root, &measured, &context, options, &mut stages)?;
    stages.reached();

    drop(builder);
    stages.reached();
    stages.reached();

    log_layout_measure_telemetry(root, &stages);

    Ok(LayoutMeasurements::new(measured, semantics, layout_tree))
}

fn finish_placement_and_outputs(
    applier: &ApplierHandle<MemoryApplier>,
    root: NodeId,
    measured: &MeasuredNode,
    context: &AppContext,
    options: MeasureLayoutOptions,
    stages: &mut LayoutStages,
) -> Result<(Option<LayoutTree>, Option<SemanticsTree>), NodeError> {
    let tree = &mut BorrowedTree::of(applier);
    finish_placement(tree, root, context);
    stages.reached();
    if !options.build_layout_tree && !options.collect_semantics {
        return Ok((None, None));
    }
    finish_layout_outputs(tree, root, measured, options)
}

fn finish_layout_outputs(
    tree: &mut BorrowedTree<'_>,
    root: NodeId,
    measured: &MeasuredNode,
    options: MeasureLayoutOptions,
) -> Result<(Option<LayoutTree>, Option<SemanticsTree>), NodeError> {
    let layout_tree = if options.build_layout_tree {
        Some(build_layout_tree(tree, root, measured)?)
    } else {
        None
    };
    let semantics = if options.collect_semantics {
        let semantics_tree = if let Some(layout_tree) = layout_tree.as_ref() {
            clear_semantics_dirty_flags(tree, root)?;
            build_semantics_tree_from_layout_tree(layout_tree)
        } else {
            build_semantics_tree_from_live_nodes(tree, root, measured)?
        };
        Some(semantics_tree)
    } else {
        None
    };
    Ok((layout_tree, semantics))
}

fn process_pending_layout_repasses(
    context: &AppContext,
    applier: &mut MemoryApplier,
    root: NodeId,
) -> Result<(), NodeError> {
    context.mark_slice_repasses_stale(applier);
    let measure_repass_nodes = context.take_measure_repass_nodes();
    let repass_nodes = context.take_layout_repass_nodes();
    if measure_repass_nodes.is_empty() && repass_nodes.is_empty() {
        return Ok(());
    }
    for node_id in measure_repass_nodes {
        cranpose_core::bubble_measure_dirty(applier as &mut dyn Applier, node_id);
    }
    for node_id in repass_nodes {
        cranpose_core::bubble_layout_dirty(applier as &mut dyn Applier, node_id);
    }
    applier.get_mut(root)?.mark_descendant_needs_layout(false);
    Ok(())
}

/// A layout pass's builder, with the frame arena it took from `context` and
/// gives back when dropped.
struct LayoutBuilder<'a> {
    state: Rc<LayoutBuilderState>,
    context: &'a AppContext,
}

impl<'a> LayoutBuilder<'a> {
    fn new_with_epoch(
        applier: ApplierHandle<MemoryApplier>,
        epoch: u32,
        context: &'a Rc<AppContext>,
    ) -> Self {
        Self {
            state: Rc::new(LayoutBuilderState::new_with_epoch(
                applier,
                epoch,
                Rc::clone(context),
            )),
            context,
        }
    }
}

impl Drop for LayoutBuilder<'_> {
    fn drop(&mut self) {
        if Rc::strong_count(&self.state) != 1 {
            return;
        }
        let Ok(mut frame_arena) = self.state.frame_arena.try_borrow_mut() else {
            return;
        };
        self.context
            .replace_layout_frame_arena(std::mem::take(&mut *frame_arena));
    }
}

pub(crate) struct LayoutBuilderState {
    applier: ApplierHandle<MemoryApplier>,
    runtime_handle: RefCell<Option<RuntimeHandle>>,
    cache_epoch: u32,
    cache_floor: u32,
    child_error: layout_runtime_state::ChildErrorSlot,
    frame_arena: RefCell<FrameLayoutArena>,
    /// The context the pass lays out in, which takes the nodes whose
    /// geometry it changed.
    context: Rc<AppContext>,
    // Read once a pass: `None` while the measure telemetry is off.
    measure_telemetry: Option<NodeMeasureTelemetry>,
}

enum LayoutNodeVisit<'a> {
    Cached(MeasuredNode),
    /// Only nodes below this one changed: its measurement holds unless a
    /// changed child measures differently.
    Keep(KeptNode),
    Measure(LayoutNodeMeasure<'a>),
}

struct LayoutNodeMeasure<'a> {
    parts: Rc<LayoutParts>,
    chain: ModifierChainInputs,
    pools: Option<VecPools<'a>>,
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the bottom-up pass, the chain measure and the subcompose measure in their files"
)]
impl LayoutBuilderState {
    fn new_with_epoch(
        applier: ApplierHandle<MemoryApplier>,
        epoch: u32,
        context: Rc<AppContext>,
    ) -> Self {
        let runtime_handle = applier.borrow().runtime_handle();

        Self {
            applier,
            runtime_handle: RefCell::new(runtime_handle),
            cache_epoch: epoch,
            cache_floor: context.layout_cache_floor(),
            child_error: layout_runtime_state::ChildErrorSlot::default(),
            frame_arena: RefCell::new(context.take_layout_frame_arena()),
            context,
            measure_telemetry: NodeMeasureTelemetry::from_diagnostics(),
        }
    }

    fn with_applier_result<R>(
        &self,
        f: impl FnOnce(&mut MemoryApplier) -> Result<R, NodeError>,
    ) -> Result<R, NodeError> {
        let Ok(mut applier) = self.applier.try_borrow() else {
            return Err(NodeError::MissingContext {
                id: NodeId::default(),
                reason: "applier already borrowed",
            });
        };
        f(&mut applier)
    }

    fn measure_subcompose_node(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
    ) -> Result<MeasuredNode, NodeError> {
        enum Visit {
            Keep(subcompose_measure::KeptSubcompose),
            Measure(SubcomposeMeasureStart),
        }

        let mut keep = true;
        let started = loop {
            let Ok(mut applier) = self.applier.try_borrow() else {
                return Ok(self.subcompose_measured("fallback", MeasuredNode::default()));
            };
            let visit = match applier.get_mut(node_id) {
                Ok(node) => match node.as_any_mut().downcast_mut::<SubcomposeLayoutNode>() {
                    Some(node) => {
                        if keep {
                            node.clear_placed(&self.context);
                        }
                        if keep
                            && !node.needs_measure()
                            && !Node::needs_layout(node)
                            && node.cache().epoch() >= self.cache_floor
                            && let Some(cached) =
                                node.layout_parts().cached_measurement(constraints)
                        {
                            Visit::Keep(subcompose_measure::KeptSubcompose {
                                cached,
                                unplaced: subcompose_measure::KeptUnplaced::of(node),
                                start_revision: node.cache().revision(),
                            })
                        } else {
                            Visit::Measure(node.begin_measure())
                        }
                    }
                    None => {
                        return Ok(self.subcompose_measured("fallback", MeasuredNode::default()));
                    }
                },
                Err(NodeError::Missing { .. }) => {
                    return Ok(self.subcompose_measured("fallback", MeasuredNode::default()));
                }
                Err(err) => return Err(err),
            };
            drop(applier);
            match visit {
                Visit::Keep(kept_subcompose) => {
                    if let Some(kept) =
                        self.keep_subcompose_measurement(node_id, constraints, kept_subcompose)?
                    {
                        return Ok(self.subcompose_measured("subcompose kept", kept));
                    }
                    keep = false;
                }
                Visit::Measure(started) => break started,
            }
        };
        let measured = self.finish_subcompose_measure(node_id, constraints, started)?;
        Ok(self.subcompose_measured("subcompose", measured))
    }

    // Notes for the telemetry how `measure_subcompose_node` came to `measured`.
    #[inline]
    fn subcompose_measured(&self, kind: &'static str, measured: MeasuredNode) -> MeasuredNode {
        if let Some(telemetry) = &self.measure_telemetry {
            telemetry.note_subcompose(kind);
        }
        measured
    }

    fn measure_node(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        query: CacheQuery,
    ) -> Result<MeasuredNode, NodeError> {
        let Some(telemetry) = &self.measure_telemetry else {
            return self.measure_node_untimed(node_id, constraints, query);
        };
        self.measure_node_timed(node_id, constraints, query, telemetry)
    }

    // Out of line, so a measure without telemetry keeps no room for its
    // timing and log on the stack at each level of the tree.
    #[inline(never)]
    fn measure_node_timed(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        query: CacheQuery,
        telemetry: &NodeMeasureTelemetry,
    ) -> Result<MeasuredNode, NodeError> {
        let start = Instant::now();
        let measured = self.measure_node_untimed(node_id, constraints, query)?;
        let node = || {
            self.with_applier_result(|applier| {
                let layout = applier.typed_ref::<LayoutNode>(node_id).is_some();
                let children = PlacedChildren::of(applier, node_id).len(applier);
                Ok((layout, children))
            })
            .unwrap_or_default()
        };
        telemetry.log(node_id, constraints, (&measured, node), start);
        Ok(measured)
    }

    fn measure_node_untimed(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        query: CacheQuery,
    ) -> Result<MeasuredNode, NodeError> {
        if let Some(measured) = self.measure_layout_node(node_id, constraints, query)? {
            return Ok(measured);
        }
        self.measure_subcompose_node(node_id, constraints)
    }

    #[inline(never)]
    fn finish_subcompose_measure(
        self: &Rc<Self>,
        node_id: NodeId,
        constraints: Constraints,
        SubcomposeMeasureStart {
            handle: node_handle,
            parts,
            plan,
            measured_children,
        }: SubcomposeMeasureStart,
    ) -> Result<MeasuredNode, NodeError> {
        let subcompose_measure::SubcomposeChainMeasurement {
            size,
            offset,
            content_offset,
            explicit_lines,
            inner_constraints,
            placements,
            moved_coordinators,
            invalidations,
            composed,
        } = self.measure_subcompose_through_modifier_chain(
            &node_handle,
            &parts,
            node_id,
            plan,
            constraints,
            &measured_children,
        )?;

        let (cache, layout_state) = (parts.cache(), parts.layout_state());
        let prev_size = layout_state.size();
        if moved_coordinators && prev_size == size {
            layout_state.note_geometry_change(node_id, &self.context);
        }
        layout_state.set_size(Some(node_id), size, &self.context);
        layout_state.set_content_offset(Some(node_id), content_offset);
        parts.note_child_placements(&placements);
        cache.clear_measure_and_layout_dirt();
        self.mark_invalidations(node_id, invalidations);

        let placed_roots = node_handle.take_placed_roots();
        let alignment_lines = self.place_subcompose_children(
            (node_id, content_offset, inner_constraints),
            &placements,
            &placed_roots,
            composed.then_some(&*measured_children),
        )?;
        node_handle.recycle_placed_roots(placed_roots);
        node_handle.recycle_placement_scratch(placements);

        let measured = MeasuredNode::new(size, offset).with_alignment_lines(
            alignment_lines
                .translated(offset.y)
                .with_overrides(explicit_lines),
        );
        cache.store_measurement(constraints, measured, prev_size);
        Ok(measured)
    }

    /// The intrinsic size `kind` names of a layout node, through its modifier
    /// chain and measure policy, as Compose computes it: no measure, no
    /// placement, and the node's measurement cache stays as it was. `None`
    /// when the node is not a layout node.
    fn layout_node_intrinsic(
        self: &Rc<Self>,
        node_id: NodeId,
        kind: IntrinsicKind,
    ) -> Result<Option<f32>, NodeError> {
        let Ok(mut applier) = self.applier.try_borrow() else {
            return Ok(None);
        };
        let mut pools = VecPools::acquire(&self.frame_arena);
        let bound = applier.with_node::<LayoutNode, _>(node_id, |node| {
            let parts = Rc::clone(node.layout_parts());
            let chain = parts.runtime_state().borrow_mut().bind_node(node);
            node.children.extend_packed_into(&mut pools.child_ids);
            (parts, chain)
        });
        let (parts, chain) = match bound {
            Ok(bound) => bound,
            Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => return Ok(None),
            Err(err) => return Err(err),
        };
        let _child_errors = self.child_error.enter();
        let mut dropped_parent_data = DeferredParentDataDrop::default();
        self.bind_layout_children(
            &applier,
            (node_id, &parts),
            &pools.child_ids,
            ChildPass::Intrinsics,
            &mut dropped_parent_data,
        );
        drop(applier);
        dropped_parent_data.finish();

        let runtime_state = parts.runtime_state().borrow();
        let child_states = runtime_state.child_states();
        let child_list = layout_child_measurable::ChildMeasurableList::new(&child_states, self);
        let children = child_list.measurables(&chain);
        let value = if chain.uses_chain {
            let scope = crate::density::DensityMeasureScope::new(chain.density);
            let frame = CoordinatorFrame::new(
                runtime_state.measure_policy(),
                &scope,
                children,
                &child_states,
                &mut pools.placements,
                &mut pools.placement_indices,
            );
            runtime_state.coordinator_chain.intrinsic(&frame, kind)
        } else {
            policy_intrinsic(runtime_state.measure_policy(), children, kind)
        };
        match self.child_error.take() {
            Some(err) => Err(err),
            None => Ok(Some(value)),
        }
    }

    fn visit_layout_node(
        &self,
        node: &mut LayoutNode,
        constraints: Constraints,
        query: CacheQuery,
    ) -> LayoutNodeVisit<'_> {
        node.clear_placed(&self.context);
        let parts = node.layout_parts();
        if parts.cache().is_plain_empty() {
            parts.cache().set_epoch(self.cache_epoch);
        } else {
            if let Some(measured) = query.measurement_to_keep(node, constraints, self.cache_floor) {
                return if keep_measurement::try_keep_layout_leaf(node, parts, constraints) {
                    LayoutNodeVisit::Cached(measured)
                } else {
                    LayoutNodeVisit::Keep(KeptNode::new(parts, measured))
                };
            }
            parts.activate_cache(self.cache_epoch);
            if query.reuses()
                && !Node::layout_dirty(node)
                && let Some(cached) = parts.reuse_measurement(constraints)
            {
                node.clear_needs_measure();
                node.clear_needs_layout();
                return LayoutNodeVisit::Cached(cached);
            }
            parts.cache().clear_measurement();
        }
        let parts = Rc::clone(node.layout_parts());
        let (chain, is_empty_leaf) = {
            let mut runtime_state = parts.runtime_state().borrow_mut();
            let chain = runtime_state.bind_node(node);
            (
                chain,
                node.children.is_empty() && runtime_state.child_states().is_empty(),
            )
        };
        let pools = (!is_empty_leaf).then(|| {
            let mut pools = VecPools::acquire(&self.frame_arena);
            node.children.extend_packed_into(&mut pools.child_ids);
            pools
        });
        LayoutNodeVisit::Measure(LayoutNodeMeasure {
            parts,
            chain,
            pools,
        })
    }
}

// What a parent sees of a node that it measured. 32 bits wide, as the fields
// beside it: a copy of `MeasuredNode` has no padding to move on its own.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[repr(u32)]
pub(crate) enum ParentView {
    #[default]
    Measured,
    // A window root takes no room in its parent.
    Nothing,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct MeasuredNode {
    pub(crate) size: Size,
    pub(crate) offset: Point,
    pub(crate) alignment_lines: AlignmentLines,
    pub(crate) parent_view: ParentView,
}

impl MeasuredNode {
    fn new(size: Size, offset: Point) -> Self {
        Self {
            size,
            offset,
            alignment_lines: AlignmentLines::default(),
            parent_view: ParentView::Measured,
        }
    }

    fn with_window_root(mut self, window_root: bool) -> Self {
        if window_root {
            self.parent_view = ParentView::Nothing;
        }
        self
    }

    fn with_alignment_lines(mut self, alignment_lines: AlignmentLines) -> Self {
        self.alignment_lines = alignment_lines;
        self
    }

    pub(crate) fn alignment_lines_for_parent(&self) -> AlignmentLines {
        match self.parent_view {
            ParentView::Measured => self.alignment_lines,
            ParentView::Nothing => AlignmentLines::default(),
        }
    }

    pub(crate) fn size_for_parent(&self) -> Size {
        match self.parent_view {
            ParentView::Measured => self.size,
            ParentView::Nothing => Size::default(),
        }
    }

    pub(crate) fn size(&self) -> Size {
        self.size
    }
}

/// The intrinsic size `kind` names, of a measure policy over `measurables`.
fn policy_intrinsic(
    policy: &dyn MeasurePolicy,
    measurables: Measurables<'_>,
    kind: IntrinsicKind,
) -> f32 {
    match kind {
        IntrinsicKind::MinWidth(height) => policy.min_intrinsic_width(measurables, height),
        IntrinsicKind::MaxWidth(height) => policy.max_intrinsic_width(measurables, height),
        IntrinsicKind::MinHeight(width) => policy.min_intrinsic_height(measurables, width),
        IntrinsicKind::MaxHeight(width) => policy.max_intrinsic_height(measurables, width),
    }
}

fn clear_semantics_dirty_flags(
    tree: &mut BorrowedTree<'_>,
    node_id: NodeId,
) -> Result<(), NodeError> {
    match tree.with_node::<LayoutNode, _>(node_id, |layout| {
        layout.clear_needs_semantics();
    }) {
        Ok(()) => {}
        Err(NodeError::Missing { .. }) => {}
        Err(NodeError::TypeMismatch { .. }) => {
            match tree.with_node::<SubcomposeLayoutNode, _>(node_id, |subcompose| {
                subcompose.clear_needs_semantics();
            }) {
                Ok(()) | Err(NodeError::Missing { .. } | NodeError::TypeMismatch { .. }) => {}
                Err(err) => return Err(err),
            }
        }
        Err(err) => return Err(err),
    }

    PlacedChildren::of(tree, node_id).visit(tree, |tree, child, _, _| {
        clear_semantics_dirty_flags(tree, child)
    })
}

fn record_semantics_allocation_stats(node: &SemanticsNode, stats: &mut LayoutAllocationDebugStats) {
    stats.semantics_node_count += 1;
    stats.semantics_action_count += node.actions.len();
    stats.semantics_action_capacity += node.actions.capacity();
    stats.semantics_child_count += node.children.len();
    stats.semantics_child_capacity += node.children.capacity();
    stats.semantics_heap_bytes += node.actions.capacity() * size_of::<SemanticsAction>();
    stats.semantics_heap_bytes += node.children.capacity() * size_of::<SemanticsNode>();
    if node.details.is_some() {
        stats.semantics_heap_bytes += size_of::<SemanticsDetails>();
    }

    if let Some(description) = &node.description {
        stats.semantics_description_count += 1;
        stats.semantics_description_bytes += description.capacity();
        stats.semantics_heap_bytes += description.capacity();
    }

    for child in &node.children {
        record_semantics_allocation_stats(child, stats);
    }
}

fn record_layout_box_allocation_stats(
    layout_box: &LayoutBox,
    stats: &mut LayoutAllocationDebugStats,
) {
    stats.layout_box_count += 1;
    stats.layout_box_child_count += layout_box.children.len();
    stats.layout_box_child_capacity += layout_box.children.capacity();
    stats.layout_box_heap_bytes += layout_box.children.capacity() * size_of::<LayoutBox>();
    stats.add_modifier_slice(layout_box.node_data.modifier_slices().debug_stats());

    for child in &layout_box.children {
        record_layout_box_allocation_stats(child, stats);
    }
}

fn normalize_constraints(mut constraints: Constraints) -> Constraints {
    if constraints.max_width < constraints.min_width {
        constraints.max_width = constraints.min_width;
    }
    if constraints.max_height < constraints.min_height {
        constraints.max_height = constraints.min_height;
    }
    constraints
}

#[cfg(test)]
#[path = "tests/layout_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "tests/semantics_update_tests.rs"]
mod semantics_update_tests;

#[cfg(test)]
#[path = "tests/coordinator_geometry_tests.rs"]
mod coordinator_geometry_tests;
