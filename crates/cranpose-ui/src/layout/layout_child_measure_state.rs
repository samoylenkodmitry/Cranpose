// A parent's record of each child it measures, and the bind of the
// records to the children before a pass over them.

use std::{
    cell::{Cell, Ref, RefCell},
    rc::{Rc, Weak},
};

use cranpose_core::{MemoryApplier, Node, NodeError, NodeId, NodeIdCell, PackedU64};
use cranpose_ui_graphics::shared_sort::sort_positions;
use cranpose_ui_layout::{AlignmentLines, Constraints, MeasurePolicy, Placement};
use smallvec::SmallVec;

use super::{
    LayoutBuilderState, LayoutRuntimeState, MeasuredNode,
    layout_child_measurable::LayoutChildMeasurable, layout_runtime_state::ChildStatesRef,
};
use crate::{
    modifier::{Point, SharedParentData},
    render_state::AppContext,
    subcompose_layout::{SubcomposeLayoutNode, SubcomposeSlot},
    widgets::nodes::{
        IntrinsicKind, LayoutCells, LayoutNode, LayoutParts, NodeCache,
        node_pool_limit::KEPT_CHILD_ROOM,
    },
};

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the bind of a parent's child records in their file"
)]
impl LayoutBuilderState {
    pub(super) fn bind_layout_children(
        self: &Rc<Self>,
        applier: &mut MemoryApplier,
        (node_id, parts): (NodeId, &Rc<LayoutParts>),
        child_ids: &[NodeId],
        pass: ChildPass,
    ) -> Result<(), NodeError> {
        let mut runtime_state = parts.runtime_state().borrow_mut();
        let Some(children) =
            runtime_state.bind_children(self, (node_id, parts), pass, child_ids.len())
        else {
            return Ok(());
        };
        let mut list = children.list.borrow_mut();
        let mut bound = 0;
        for &child_id in child_ids {
            if self.bind_layout_child(applier, children, &mut list, bound, child_id)? {
                bound += 1;
            }
        }
        LayoutChildren::truncate_list(children, &mut list, bound);
        Ok(())
    }

    fn bind_layout_child(
        &self,
        applier: &mut MemoryApplier,
        children: &Rc<LayoutChildren>,
        list: &mut SmallVec<[LayoutChildMeasurable; 2]>,
        position: usize,
        child_id: NodeId,
    ) -> Result<bool, NodeError> {
        if LayoutChildren::rebind_unchanged(children, list, position, child_id, self) {
            return Ok(true);
        }
        let bound = applier.with_node::<LayoutNode, _>(child_id, |child| {
            LayoutChildren::bind(
                children,
                list,
                (position, child_id),
                LayoutChildBinding {
                    parts: child.layout_parts(),
                    layout_node: true,
                    parent_data: child.parent_data(),
                    dirty: child.needs_layout() || child.needs_measure(),
                    descendant_dirty: Node::descendant_needs_layout(child),
                },
                self,
            );
        });
        match bound {
            Ok(()) => Ok(true),
            Err(NodeError::TypeMismatch { .. }) => {
                match applier.with_node::<SubcomposeLayoutNode, _>(child_id, |child| {
                    LayoutChildren::bind(
                        children,
                        list,
                        (position, child_id),
                        LayoutChildBinding {
                            parts: child.layout_parts(),
                            layout_node: false,
                            parent_data: child.parent_data(),
                            dirty: child.needs_layout() || child.needs_measure(),
                            descendant_dirty: Node::descendant_needs_layout(child),
                        },
                        self,
                    );
                }) {
                    Ok(()) => Ok(true),
                    Err(NodeError::TypeMismatch { .. } | NodeError::Missing { .. }) => Ok(false),
                    Err(err) => Err(err),
                }
            }
            Err(NodeError::Missing { .. }) => Ok(false),
            Err(err) => Err(err),
        }
    }
}

pub(super) struct LayoutChildFrame {
    pub(super) builder: Cell<Option<Rc<LayoutBuilderState>>>,
    // The first error a child recorded in the pass, boxed: most passes
    // record none.
    pub(super) error: Cell<Option<Box<NodeError>>>,
    pass: Cell<ChildPass>,
    // The node whose children the frame binds, which places them.
    parent: NodeIdCell,
    // How many of the children have a z index other than 0, as their
    // records last placed or read it.
    placed_with_z_index: Cell<u32>,
    // The parts of the parent, whose layout state notes whether it placed
    // a child with a z index.
    parent_parts: Weak<LayoutParts>,
}

const _: () = assert!(
    size_of::<LayoutChildFrame>() <= 40,
    "LayoutChildFrame stays at most 40 B"
);

// What a node binds its children for.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum ChildPass {
    // A measure of the node, which records how it read each child, for a
    // later keep of its measurement.
    #[default]
    Measure,
    // An intrinsic size of the node, which its parent asks: the record of
    // the node's last measure stays as it was.
    Intrinsics,
}

impl LayoutChildFrame {
    pub(super) fn new(parent_parts: Weak<LayoutParts>) -> Self {
        Self {
            builder: Cell::new(None),
            error: Cell::new(None),
            pass: Cell::new(ChildPass::default()),
            parent: NodeIdCell::new(None),
            placed_with_z_index: Cell::new(0),
            parent_parts,
        }
    }

    pub(super) fn bind(&self, builder: &Rc<LayoutBuilderState>, parent: NodeId, pass: ChildPass) {
        self.error.take();
        self.builder.set(Some(Rc::clone(builder)));
        self.pass.set(pass);
        self.parent.set(Some(parent));
    }

    // Counts a child whose nonzero z-index state changed from `before` to
    // `after`. The parent's layout state notes when the count leaves or
    // reaches 0.
    fn count_placed_z_index(&self, before: bool, after: bool) {
        let count = match (before, after) {
            (false, true) => self.placed_with_z_index.get() + 1,
            (true, false) => self.placed_with_z_index.get() - 1,
            _ => return,
        };
        self.placed_with_z_index.set(count);
        if count <= 1
            && let Some(parent) = self.parent_parts.upgrade()
        {
            parent
                .layout_state()
                .set_places_children_with_z_index(count > 0);
        }
    }

    pub(super) fn measures(&self) -> bool {
        self.pass.get() == ChildPass::Measure
    }

    pub(super) fn unbind(&self) {
        self.builder.take();
    }

    // Makes the frame, which no child's record holds, the frame of a new
    // node with the same parts.
    fn start_over(&self) {
        self.unbind();
        self.error.take();
        self.pass.set(ChildPass::default());
        self.parent.set(None);
        self.placed_with_z_index.set(0);
    }

    fn record_error(&self, err: NodeError) {
        if !read_cell(&self.builder, Option::is_some) {
            return;
        }
        let first = self.error.take();
        self.error.set(first.or_else(|| Some(Box::new(err))));
    }
}

pub(super) struct LayoutChildBinding<'a> {
    pub(super) parts: &'a Rc<LayoutParts>,
    // Whether the child is a layout node, whose size and placed flag its
    // parent's measure writes: a subcompose node writes its own.
    pub(super) layout_node: bool,
    pub(super) parent_data: SharedParentData,
    // The child's own layout or measure is dirty.
    pub(super) dirty: bool,
    // Only nodes below the child are dirty.
    pub(super) descendant_dirty: bool,
}

// Bit flags packed into the upper byte of `LayoutChildMeasureState::slot_and_flags`.
const SLOT_MASK: u32 = SubcomposeSlot::MAX_RAW;
const FLAGS_SHIFT: u32 = 24;
const FLAG_LAYOUT_NODE: u32 = 1 << FLAGS_SHIFT;
const FLAG_FORCE_REMEASURE: u32 = 1 << (FLAGS_SHIFT + 1);
const FLAG_READ_INTRINSICS: u32 = 1 << (FLAGS_SHIFT + 2);
const FLAG_MEASURED_THIS_PASS: u32 = 1 << (FLAGS_SHIFT + 3);
const FLAG_HAS_IN_PARENT: u32 = 1 << (FLAGS_SHIFT + 4);
const FLAG_COUNTED_Z_INDEX: u32 = 1 << (FLAGS_SHIFT + 5);
const FLAG_HAS_MEASURED_CONSTRAINTS: u32 = 1 << (FLAGS_SHIFT + 6);

// A parent's record of one child. It sits in the child's parts, as a node
// has one parent: the parent lists the parts of its children, and reads
// and writes each child's record there. Its shared values sit in `Cell`s,
// read by take and put back, where a `RefCell`'s borrow flag would take a
// word of every record.
pub(crate) struct LayoutChildMeasureState {
    // The child, `None` until a parent binds the record.
    node_id: NodeIdCell,
    // The children list and frame of the parent that bound the record last,
    // held weak so parent and child records form no cycle; `None` once that
    // parent let the child go.
    frame: Cell<Option<Weak<LayoutChildren>>>,
    // The revision of the child's cache when the record last read the child.
    revision: Cell<u32>,
    pub(super) cache_epoch: Cell<PackedU64>,
    pub(super) parent_data: Cell<SharedParentData>,
    // The constraints the parent's last measure gave the child (valid when
    // `FLAG_HAS_MEASURED_CONSTRAINTS` is set).
    measured_constraints: Cell<Constraints>,
    // Where the parent's last measure placed the child (valid when
    // `FLAG_HAS_IN_PARENT` is set).
    in_parent_offset: Cell<Point>,
    // Low 24 bits: `Option<SubcomposeSlot>` (0 = None); high 8 bits: `FLAG_*`.
    slot_and_flags: Cell<u32>,
}

const _: () = assert!(
    size_of::<LayoutChildMeasureState>() <= 64,
    "LayoutChildMeasureState stays at most 64 B"
);

impl Default for LayoutChildMeasureState {
    fn default() -> Self {
        Self {
            node_id: NodeIdCell::new(None),
            frame: Cell::new(None),
            revision: Cell::new(0),
            cache_epoch: Cell::default(),
            parent_data: Cell::default(),
            measured_constraints: Cell::new(Constraints::tight(0.0, 0.0)),
            in_parent_offset: Cell::new(Point::default()),
            slot_and_flags: Cell::new(FLAG_FORCE_REMEASURE),
        }
    }
}

// Runs `read` on what `cell` holds and puts it back. `read` must not reach
// the same cell again.
pub(super) fn read_cell<T: Default, R>(cell: &Cell<T>, read: impl FnOnce(&T) -> R) -> R {
    let value = cell.take();
    let result = read(&value);
    cell.set(value);
    result
}

impl LayoutChildMeasureState {
    #[inline]
    fn flag(&self, bit: u32) -> bool {
        (self.slot_and_flags.get() & bit) != 0
    }

    #[inline]
    fn set_flag(&self, bit: u32, value: bool) {
        let bits = self.slot_and_flags.get();
        self.slot_and_flags
            .set(if value { bits | bit } else { bits & !bit });
    }

    #[inline]
    pub(super) fn subcompose_slot(&self) -> Option<SubcomposeSlot> {
        SubcomposeSlot::from_packed(self.slot_and_flags.get() & SLOT_MASK)
    }

    #[inline]
    pub(super) fn set_subcompose_slot(&self, slot: Option<SubcomposeSlot>) {
        let flags = self.slot_and_flags.get() & !SLOT_MASK;
        let raw = slot.map_or(0, SubcomposeSlot::packed);
        self.slot_and_flags.set(flags | raw);
    }

    #[inline]
    pub(super) fn is_layout_node(&self) -> bool {
        self.flag(FLAG_LAYOUT_NODE)
    }

    #[inline]
    pub(super) fn force_remeasure(&self) -> bool {
        self.flag(FLAG_FORCE_REMEASURE)
    }

    #[inline]
    pub(super) fn set_force_remeasure(&self, value: bool) {
        self.set_flag(FLAG_FORCE_REMEASURE, value);
    }

    #[inline]
    pub(super) fn read_intrinsics(&self) -> bool {
        self.flag(FLAG_READ_INTRINSICS)
    }

    #[inline]
    pub(super) fn set_read_intrinsics(&self, value: bool) {
        self.set_flag(FLAG_READ_INTRINSICS, value);
    }

    #[inline]
    pub(super) fn measured_this_pass(&self) -> bool {
        self.flag(FLAG_MEASURED_THIS_PASS)
    }

    #[inline]
    pub(super) fn set_measured_this_pass(&self, value: bool) {
        self.set_flag(FLAG_MEASURED_THIS_PASS, value);
    }

    #[inline]
    pub(super) fn take_measured_this_pass(&self) -> bool {
        let was = self.measured_this_pass();
        if was {
            self.set_measured_this_pass(false);
        }
        was
    }

    #[inline]
    pub(super) fn in_parent_offset(&self) -> Option<Point> {
        self.flag(FLAG_HAS_IN_PARENT)
            .then(|| self.in_parent_offset.get())
    }

    #[inline]
    pub(super) fn measured_constraints(&self) -> Option<Constraints> {
        self.flag(FLAG_HAS_MEASURED_CONSTRAINTS)
            .then(|| self.measured_constraints.get())
    }

    #[inline]
    pub(super) fn set_measured_constraints(&self, constraints: Option<Constraints>) {
        match constraints {
            Some(constraints) => {
                self.measured_constraints.set(constraints);
                self.set_flag(FLAG_HAS_MEASURED_CONSTRAINTS, true);
            }
            None => self.set_flag(FLAG_HAS_MEASURED_CONSTRAINTS, false),
        }
    }

    pub(super) fn set_in_parent_offset(&self, offset: Option<Point>) {
        match offset {
            Some(offset) => {
                self.in_parent_offset.set(offset);
                self.set_flag(FLAG_HAS_IN_PARENT, true);
            }
            None => {
                self.set_flag(FLAG_HAS_IN_PARENT, false);
            }
        }
    }

    // The child the record is of.
    pub(super) fn child_id(&self) -> NodeId {
        self.node_id.get().unwrap_or_default()
    }

    // Whether `children`'s parent holds the record.
    fn is_of(&self, children: &Rc<LayoutChildren>) -> bool {
        self.is_of_ptr(Rc::as_ptr(children))
    }

    fn is_of_ptr(&self, children: *const LayoutChildren) -> bool {
        read_cell(&self.frame, |held| {
            held.as_ref()
                .is_some_and(|weak| std::ptr::eq(weak.as_ptr(), children))
        })
    }

    // Runs `read` on the parent's frame while the parent is still alive.
    fn with_frame<R>(&self, read: impl FnOnce(&LayoutChildFrame) -> R) -> Option<R> {
        read_cell(&self.frame, |frame| {
            let children = frame.as_ref()?.upgrade()?;
            Some(read(&children.frame))
        })
    }

    // Whether the pass that binds the record measures its parent.
    pub(super) fn measures(&self) -> bool {
        self.with_frame(LayoutChildFrame::measures).unwrap_or(false)
    }

    // The builder of the pass the record's parent is bound to.
    pub(super) fn builder(&self) -> Option<Rc<LayoutBuilderState>> {
        self.with_frame(|frame| read_cell(&frame.builder, Clone::clone))
            .flatten()
    }

    // Runs `read` on the builder of the pass the record's parent is bound
    // to; `None` while it is bound to none.
    pub(super) fn with_builder<R>(&self, read: impl FnOnce(&LayoutBuilderState) -> R) -> Option<R> {
        self.with_frame(|frame| read_cell(&frame.builder, |builder| builder.as_deref().map(read)))
            .flatten()
    }

    fn record_error(&self, err: NodeError) {
        self.with_frame(|frame| frame.record_error(err));
    }

    // Whether `policy` reads a change from the parent data of the record's
    // last bind to `data`. A record no parent holds reads it as changed.
    pub(super) fn reads_parent_data_change(
        &self,
        policy: &dyn MeasurePolicy,
        data: &SharedParentData,
    ) -> bool {
        if !read_cell(&self.frame, Option::is_some) {
            return true;
        }
        read_cell(&self.parent_data, |bound| {
            !bound.same(data)
                && bound
                    .read(|bound| data.read(|data| policy.reads_parent_data_change(bound, data)))
        })
    }

    // Notes whether the child has a nonzero z index and updates its parent's
    // count of children placed with a z index.
    fn note_z_index(&self, has_z_index: bool) {
        let before = self.flag(FLAG_COUNTED_Z_INDEX);
        if before == has_z_index {
            return;
        }
        self.set_flag(FLAG_COUNTED_Z_INDEX, has_z_index);
        self.with_frame(|frame| frame.count_placed_z_index(before, has_z_index));
    }

    // Takes the record from the parent that holds it: the child leaves
    // that parent's count of children placed with a z index, and the record
    // starts over.
    fn release(&self) {
        self.note_z_index(false);
        self.frame.take();
        self.set_measured_constraints(None);
        self.slot_and_flags
            .set((self.slot_and_flags.get() & FLAG_LAYOUT_NODE) | FLAG_FORCE_REMEASURE);
    }

    // Takes the record from its parent, as its node leaves the tree, and
    // makes it the record of a node no parent bound yet.
    pub(crate) fn start_over(&self) {
        self.release();
        self.node_id.set(None);
        self.set_flag(FLAG_LAYOUT_NODE, false);
        self.revision.set(0);
        self.cache_epoch.set(PackedU64::default());
        self.parent_data.take();
    }

    // `measures` tells whether the pass measures the record's parent.
    fn bind_cache(
        &self,
        cache: &NodeCache,
        (dirty, descendant_dirty): (bool, bool),
        measures: bool,
        pass: &LayoutBuilderState,
    ) {
        let child_epoch = cache.epoch();
        let stale = dirty || child_epoch < pass.cache_floor;
        let cache_epoch = if stale { pass.cache_epoch } else { child_epoch };
        cache.activate(cache_epoch);
        self.cache_epoch.set(PackedU64::new(cache_epoch));
        self.set_force_remeasure(stale || descendant_dirty);
        if measures {
            self.set_measured_this_pass(false);
            self.set_measured_constraints(None);
            self.set_read_intrinsics(false);
        }
    }
}

// A child as its parent's measure reaches it: the child's parts, with the
// parent's record of the child in them.
#[expect(
    clippy::multiple_inherent_impl,
    reason = "what a parent does with a child's parts, beside its record"
)]
impl LayoutParts {
    // Binds the child `child_id`, whose parts these are, for a measure of
    // the parent whose frame is `frame`. A child with only dirty nodes
    // below it keeps its cache: it measures again, but may keep its
    // measurement. A record another parent held leaves that parent first.
    pub(super) fn bind_child(
        &self,
        child_id: NodeId,
        binding: &LayoutChildBinding<'_>,
        children: &Rc<LayoutChildren>,
        pass: &LayoutBuilderState,
    ) {
        let record = self.record();
        if !record.is_of(children) {
            record.release();
            record.frame.set(Some(Rc::downgrade(children)));
        }
        record.node_id.set(Some(child_id));
        let cache = self.cache();
        let dirt = (binding.dirty, binding.descendant_dirty);
        record.bind_cache(cache, dirt, children.frame.measures(), pass);
        record.revision.set(cache.revision());
        record.note_z_index(self.layout_state().z_index() != 0.0);
        record.set_flag(FLAG_LAYOUT_NODE, binding.layout_node);
        record.parent_data.set(binding.parent_data.clone());
    }

    // Binds the record again to the layout node it holds, for the parent
    // whose children list is `children`, without a look at the node, while
    // the node's cache has the revision of the record's last read: the node's
    // parent data is then as the record holds it, and the node's flags sit in
    // its cache. `false` otherwise.
    fn rebind_unchanged(&self, children: &Rc<LayoutChildren>, pass: &LayoutBuilderState) -> bool {
        let record = self.record();
        let cache = self.cache();
        let unchanged = record.is_layout_node()
            && cache.revision() == record.revision.get()
            && record.is_of(children);
        if unchanged {
            let dirt = cache.dirt();
            let dirty = dirt.measure || dirt.layout;
            record.bind_cache(
                cache,
                (dirty, dirt.descendant.layout),
                children.frame.measures(),
                pass,
            );
        }
        unchanged
    }

    // Runs `f` on the child's layout state with the context of the pass it
    // measures in; nothing while it is bound to no pass.
    pub(super) fn with_pass_layout_state(&self, f: impl FnOnce(&LayoutCells, &AppContext)) {
        let record = self.record();
        if !record.is_layout_node() {
            return;
        }
        record.with_builder(|builder| f(self.layout_state(), &builder.context));
    }

    // Places the child where its parent's placement says.
    pub(super) fn place_at(&self, position: Point, z_index: f32) {
        let record = self.record();
        self.place_retained(position);
        if self.layout_state().z_index().to_bits() != z_index.to_bits() {
            record.note_z_index(z_index != 0.0);
            self.layout_state()
                .set_z_index(Some(record.child_id()), z_index);
        }
    }

    pub(super) fn place_retained(&self, position: Point) {
        let record = self.record();
        record.with_frame(|frame| {
            read_cell(&frame.builder, |builder| {
                let Some(builder) = builder.as_ref() else {
                    return;
                };
                self.layout_state().place(
                    Some(record.child_id()),
                    position,
                    frame.parent.get(),
                    &builder.context,
                );
            });
        });
    }

    // Counts the child unplaced in this pass: its parent's last measure
    // neither measured nor placed it, so the scene drops what it drew.
    #[inline]
    fn unplace(&self) {
        if self.layout_state().is_placed() {
            self.unplace_placed();
        }
    }

    // Out of line: a child its parent leaves unmeasured stays so for many
    // passes, and only the first finds it placed.
    #[cold]
    #[inline(never)]
    fn unplace_placed(&self) {
        let record = self.record();
        record.with_builder(|builder| {
            self.layout_state()
                .clear_placed(Some(record.child_id()), &builder.context);
        });
    }

    // The intrinsic size of a child that is a layout node, from its
    // modifier chain and measure policy, without measuring it. `None` for
    // another node type, which measures for it.
    pub(super) fn layout_intrinsic(&self, kind: IntrinsicKind) -> Option<f32> {
        let record = self.record();
        let builder = record.builder()?;
        match builder.layout_node_intrinsic(record.child_id(), kind) {
            Ok(value) => value,
            Err(err) => {
                record.record_error(err);
                Some(0.0)
            }
        }
    }

    fn perform_measure(&self, constraints: Constraints) -> Result<MeasuredNode, NodeError> {
        let record = self.record();
        let builder = record.builder().ok_or_else(|| NodeError::MissingContext {
            id: record.child_id(),
            reason: "layout child applier not configured",
        })?;
        builder.measure_node(record.child_id(), constraints)
    }

    pub(super) fn measure_cached(&self, constraints: Constraints) -> Option<MeasuredNode> {
        let record = self.record();
        let measures = record.measures();
        if measures {
            record.set_measured_constraints(Some(constraints));
        }
        let cache = self.cache();
        cache.activate(record.cache_epoch.get().get());
        if !record.force_remeasure()
            && let Some(cached) = cache.get_measurement(constraints)
        {
            // A measure clears the placed flag the parent's placement sets
            // again; a child it no longer places then leaves the scene.
            if measures {
                self.with_pass_layout_state(|state, context| {
                    state.clear_placed(Some(record.child_id()), context);
                });
            }
            return Some(cached);
        }

        match self.perform_measure(constraints) {
            Ok(measured) => {
                record.set_force_remeasure(false);
                cache.store_measurement(constraints, measured);
                Some(measured)
            }
            Err(err) => {
                record.record_error(err);
                None
            }
        }
    }
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "a node's children records in their file"
)]
impl LayoutRuntimeState {
    pub(super) fn child_states(&self) -> ChildStatesRef<'_> {
        ChildStatesRef(
            self.children
                .as_ref()
                .map(|children| Ref::map(children.list.borrow(), |list| list.as_slice())),
        )
    }

    // Binds the children's frame of the node `parent` to `builder` for a
    // pass over `count` children. A node with no children binds nothing and
    // holds no lists: one that took the shell of a parent lets its lists go.
    pub(super) fn bind_children(
        &mut self,
        builder: &Rc<LayoutBuilderState>,
        (parent, parts): (NodeId, &Rc<LayoutParts>),
        pass: ChildPass,
        count: usize,
    ) -> Option<&Rc<LayoutChildren>> {
        if count == 0 {
            if let Some(children) = self.children.take() {
                let mut list = children.list.borrow_mut();
                LayoutChildren::truncate_list(&children, &mut list, 0);
            }
            return None;
        }
        let children = self
            .children
            .get_or_insert_with(|| Rc::new(LayoutChildren::with_capacity(count, parts)));
        children.frame.bind(builder, parent, pass);
        Some(children)
    }

    pub(super) fn unbind_children(&self) {
        if let Some(children) = &self.children {
            children.frame.unbind();
        }
    }

    // Lets go of every child, as the node leaves the tree: the list keeps
    // its room for up to `KEPT_CHILD_ROOM` children.
    pub(super) fn release_children(&mut self) {
        if let Some(children) = &self.children {
            let mut list = children.list.borrow_mut();
            LayoutChildren::truncate_list(children, &mut list, 0);
            if list.capacity() > KEPT_CHILD_ROOM {
                *list = SmallVec::new();
            }
        }
    }

    // Makes the children's frame the frame of a new node, in place: false
    // while a child's record still holds it.
    pub(super) fn restart_child_frame(&self) -> bool {
        self.children.as_ref().is_none_or(|children| {
            let unique = Rc::weak_count(children) == 0;
            if unique {
                children.frame.start_over();
            }
            unique
        })
    }

    // The first error a child recorded in the pass, taken.
    pub(super) fn take_child_error(&self) -> Option<NodeError> {
        self.children
            .as_ref()
            .and_then(|children| children.frame.error.take())
            .map(|err| *err)
    }

    // Places the children the last measure measured and notes in each
    // child's record where the measure placed it; a child it did not
    // measure keeps nothing.
    pub(super) fn place_measured_children(
        &self,
        placements: &[Placement],
        placement_indices: &[usize],
        content_offset: Point,
    ) {
        let child_states = self.child_states();
        for (index, child) in child_states.iter().enumerate() {
            let record = child.record();
            if !record.take_measured_this_pass() {
                record.set_in_parent_offset(None);
                child.unplace();
                continue;
            }
            let Some(measured) = child.cache().held_measurement() else {
                record.set_in_parent_offset(None);
                continue;
            };
            let child_id = record.child_id();
            let placement = placement_for_child(placements, placement_indices, index, child_id);
            let base_position = placement_position(placement);
            let position = Point {
                x: base_position.x + measured.offset.x,
                y: base_position.y + measured.offset.y,
            };
            if let Some(placement) = placement {
                child.place_at(position, placement.z_index);
            }
            record.set_in_parent_offset(Some(Point {
                x: content_offset.x + base_position.x,
                y: content_offset.y + base_position.y,
            }));
        }
    }
}

fn placement_position(placement: Option<&Placement>) -> Point {
    placement.map_or_default(|placement| Point {
        x: placement.x,
        y: placement.y,
    })
}

pub(super) fn inherited_alignment_lines(
    child_states: &[LayoutChildMeasurable],
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) -> AlignmentLines {
    index_placements(child_states, placements, placement_indices);
    let mut lines = AlignmentLines::default();
    for (index, child) in child_states.iter().enumerate() {
        let record = child.record();
        if !record.measured_this_pass() {
            continue;
        }
        let placement =
            placement_for_child(placements, placement_indices, index, record.child_id());
        if let Some(measured) = child.cache().held_measurement() {
            lines.merge(
                measured
                    .alignment_lines_for_parent()
                    .translated(placement_position(placement).y),
            );
        }
    }
    lines
}

// Leaves `placement_indices` empty when `placements` follow the children
// in their order, which `placement_for_child` then reads by position, and
// otherwise fills it with the placements' positions by child id.
pub(super) fn index_placements(
    child_states: &[LayoutChildMeasurable],
    placements: &[Placement],
    placement_indices: &mut Vec<usize>,
) {
    placement_indices.clear();
    let in_child_order = placements.len() == child_states.len()
        && placements
            .iter()
            .zip(child_states)
            .all(|(placement, child)| placement.node_id == child.record().child_id());
    if !in_child_order {
        placement_indices.extend(0..placements.len());
        // The sort every caller shares: a sort of its own for these positions
        // costs a 32-bit board 9.6 KB of flash.
        sort_positions(placement_indices, &mut |a, b| {
            (placements[a].node_id, a).cmp(&(placements[b].node_id, b))
        });
    }
}

pub(super) fn placement_for_child<'a>(
    placements: &'a [Placement],
    indices: &[usize],
    child_index: usize,
    node_id: NodeId,
) -> Option<&'a Placement> {
    let index = if indices.is_empty() {
        child_index
    } else {
        let first = indices.partition_point(|&index| placements[index].node_id < node_id);
        *indices.get(first)?
    };
    placements
        .get(index)
        .filter(|placement| placement.node_id == node_id)
}

// What a node keeps for measuring its children, in their order, alongside
// the frame those children borrow during a pass — combined into one `Rc`
// allocation per parent. Up to two children fit inline in the 24-byte
// `SmallVec` header with no separate backing allocation.
pub(super) struct LayoutChildren {
    pub(super) frame: LayoutChildFrame,
    list: RefCell<SmallVec<[LayoutChildMeasurable; 2]>>,
}

const _: () = assert!(
    size_of::<LayoutChildren>() <= 72,
    "LayoutChildren stays at most 72 B"
);

impl LayoutChildren {
    #[cfg(test)]
    pub(super) fn empty() -> Self {
        Self {
            frame: LayoutChildFrame::new(Weak::new()),
            list: RefCell::new(SmallVec::new()),
        }
    }

    fn with_capacity(count: usize, parent_parts: &Rc<LayoutParts>) -> Self {
        Self {
            frame: LayoutChildFrame::new(Rc::downgrade(parent_parts)),
            list: RefCell::new(SmallVec::with_capacity(count)),
        }
    }

    // Binds again the child at `position`, when it is `child_id` and its
    // record holds: see `LayoutParts::rebind_unchanged`.
    #[inline]
    fn rebind_unchanged(
        this: &Rc<Self>,
        list: &[LayoutChildMeasurable],
        position: usize,
        child_id: NodeId,
        pass: &LayoutBuilderState,
    ) -> bool {
        list.get(position).is_some_and(|child| {
            child.record().node_id.get() == Some(child_id) && child.rebind_unchanged(this, pass)
        })
    }

    // Binds the child `child_id`, as `binding` reads it, at `position`,
    // for a pass `bind_children` bound.
    fn bind(
        this: &Rc<Self>,
        list: &mut SmallVec<[LayoutChildMeasurable; 2]>,
        (position, child_id): (usize, NodeId),
        binding: LayoutChildBinding<'_>,
        pass: &LayoutBuilderState,
    ) {
        let here = list
            .get(position)
            .is_some_and(|child| Rc::ptr_eq(child, binding.parts));
        if !here {
            Self::bind_at(list, position, binding.parts);
        }
        binding.parts.bind_child(child_id, &binding, this, pass);
    }

    // Lets go of the children from `len` on. Inlined: a bind nearly always
    // keeps every child.
    #[inline]
    fn truncate_list(this: &Rc<Self>, list: &mut SmallVec<[LayoutChildMeasurable; 2]>, len: usize) {
        if len < list.len() {
            Self::release_from(this, list, len);
        }
    }

    // Lets go of the children from `len` on: each record this node still
    // holds starts over.
    #[inline(never)]
    fn release_from(this: &Rc<Self>, list: &mut SmallVec<[LayoutChildMeasurable; 2]>, len: usize) {
        for child in &list[len..] {
            if child.record().is_of(this) {
                child.record().release();
            }
        }
        list.truncate(len);
    }

    // Puts `parts`, a child's, at `position`: from further on, where the
    // child was, or as a new entry.
    #[inline(never)]
    fn bind_at(
        list: &mut SmallVec<[LayoutChildMeasurable; 2]>,
        position: usize,
        parts: &Rc<LayoutParts>,
    ) {
        let from = match list[position..]
            .iter()
            .position(|child| Rc::ptr_eq(child, parts))
        {
            Some(offset) => position + offset,
            None => {
                list.push(LayoutChildMeasurable::new(Rc::clone(parts)));
                list.len() - 1
            }
        };
        list.swap(position, from);
    }
}

// A node that goes lets its children go.
impl Drop for LayoutChildren {
    fn drop(&mut self) {
        let this: *const Self = self;
        for child in self.list.get_mut().drain(..) {
            if child.record().is_of_ptr(this) {
                child.record().release();
            }
        }
    }
}
