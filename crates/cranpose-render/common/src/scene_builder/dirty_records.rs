//! How a scene update finds the records of its dirty nodes: through the
//! store's table of node records, with what each record's parent passes to
//! its children worked out from the records above it.

use cranpose_core::{MemoryApplier, NodeId, RecordId, collections::map::HashMap};

use super::{
    AbsOrigin, GraphChanges, Inherited, Level, LowerContext, ParentOrigin,
    TranslateAncestorContext, inline_leaf::fold_kept_leaf, layer_identity, lend_placed_node_data,
    note_space_change, owned_leaf::update_dirty_owned_leaf, parent_origin::ChildrenOrigin,
    rebuild_tracking_hits, redraw_retained_layer, release_for_rebuild, try_update_retained_layer,
    update_dirty_inline, write_node_layer,
};
use crate::{
    NodeUpdate,
    scene_store::{Item, NodeLocation, RecordKind, SceneStore},
};

// A dirty node in the order its update takes: the depth of its outermost
// record, the record that holds that one, and the node.
pub(crate) type DirtyPlace = (u32, RecordId, NodeId);

// Updates the records of the nodes in `dirty` that the store draws, each
// with its update, and takes those nodes out of `dirty`: the nodes the store
// holds no record of stay. `order` is room for the nodes. `None` when the
// data of a node is gone.
pub(super) fn update_dirty_records(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    dirty: &mut HashMap<NodeId, NodeUpdate>,
    order: &mut Vec<DirtyPlace>,
) -> Option<GraphChanges> {
    order.clear();
    order.extend(dirty.keys().filter_map(|&node| {
        let parent = dirty_parent(store, node)?;
        Some((0, parent, node))
    }));
    // The update of a record may rewrite or drop the records beneath it, so
    // the records nearest the root go first. Siblings come together, and
    // share what the records above them pass down.
    if order.len() > 1 {
        for (depth_of, parent, _) in order.iter_mut() {
            *depth_of = depth(store, *parent);
        }
        order.sort_unstable();
    }
    let mut changes = GraphChanges::default();
    let mut last: Option<Lineage> = None;
    for &(_, _, node) in order.iter() {
        let Some(target) = dirty_target(store, node) else {
            continue;
        };
        let parent = target.parent();
        let Some(kind) = dirty.remove(&node) else {
            continue;
        };
        if last
            .as_ref()
            .is_some_and(|lineage| lineage.children.record() != parent)
        {
            last = None;
        }
        let lineage = last.get_or_insert_with(|| Lineage::of(store, parent));
        changes |= match target {
            DirtyTarget::Record { record, .. } => {
                update_dirty_record(applier, store, (record, node, kind), lineage, dirty)?
            }
            DirtyTarget::OwnedLeaf { leaf } => {
                let pass = ParentPass::of(store, lineage);
                if pass.in_space {
                    note_space_change();
                }
                if !update_dirty_owned_leaf(applier, store, (leaf, node, kind))? {
                    schedule_parent_reconcile(store, parent, node, dirty)?;
                }
                GraphChanges::default()
            }
        };
    }
    Some(changes)
}

enum DirtyTarget {
    Record {
        parent: RecordId,
        record: RecordId,
    },
    OwnedLeaf {
        leaf: crate::scene_store::OwnedLeafRef,
    },
}

impl DirtyTarget {
    fn parent(&self) -> RecordId {
        match *self {
            Self::Record { parent, .. } => parent,
            Self::OwnedLeaf { leaf } => leaf.parent.id,
        }
    }
}

fn dirty_parent(store: &SceneStore, node: NodeId) -> Option<RecordId> {
    dirty_target(store, node).map(|target| target.parent())
}

fn dirty_target(store: &SceneStore, node: NodeId) -> Option<DirtyTarget> {
    match store.locate(node)? {
        NodeLocation::Record(mut record) => {
            while let Some(parent) = store.parent(record)
                && store.kind(parent) == RecordKind::Wrapper
                && store.node(parent) == Some(node)
            {
                record = parent;
            }
            let parent = store.parent(record)?;
            Some(DirtyTarget::Record { parent, record })
        }
        NodeLocation::OwnedLeaf(leaf) => Some(DirtyTarget::OwnedLeaf { leaf }),
    }
}

// How many records hold `record`.
fn depth(store: &SceneStore, mut record: RecordId) -> u32 {
    let mut depth = 0;
    while let Some(parent) = store.parent(record) {
        depth += 1;
        record = parent;
    }
    depth
}

fn update_dirty_record(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (record, node, kind): (RecordId, NodeId, NodeUpdate),
    lineage: &Lineage,
    dirty: &mut HashMap<NodeId, NodeUpdate>,
) -> Option<GraphChanges> {
    let pass = ParentPass::of(store, lineage);
    // A dirty record in 3D, or one beneath a record in 3D, changes what lies
    // in 3D.
    if pass.in_space || store.layer(record).graphics_layer().space.is_some() {
        note_space_change();
    }
    if store.kind(record) == RecordKind::Leaf {
        let context = pass.lower_context(None);
        let window = |store: &SceneStore| *lineage.children.read(store);
        let hits =
            update_dirty_inline(applier, store, (record, node, kind), context, window, dirty)?;
        return Some(GraphChanges::hits(hits));
    }
    let changes = update_dirty_layer(applier, store, (record, node, kind), dirty, (pass, lineage))?;
    if fold_kept_leaf(applier, store, record, pass.inherited.parent_content_offset) {
        schedule_parent_reconcile(store, lineage.children.record(), node, dirty)?;
    }
    Some(changes)
}

fn schedule_parent_reconcile(
    store: &SceneStore,
    parent: RecordId,
    child_node: NodeId,
    dirty: &mut HashMap<NodeId, NodeUpdate>,
) -> Option<()> {
    let parent_node = store.layer(parent).node_id()?;
    dirty.insert(parent_node, NodeUpdate::Content);
    dirty.insert(child_node, NodeUpdate::Content);
    Some(())
}

// What the records from the root down to one parent record pass to its
// children, shared by the dirty records beneath that parent.
struct Lineage {
    // Where the children of the parent lie, worked out at the first read:
    // only an update that publishes window origins reads it.
    children: ChildrenOrigin,
    // Whether the parent or a record above it translates its content.
    translated: bool,
    // Whether the parent or a record above it lies in 3D.
    in_space: bool,
}

impl Lineage {
    fn of(store: &SceneStore, parent: RecordId) -> Self {
        let mut lineage = Self {
            children: ChildrenOrigin::of(parent),
            translated: false,
            in_space: false,
        };
        let mut record = Some(parent);
        while let Some(current) = record
            && !(lineage.translated && lineage.in_space)
        {
            let layer = store.layer(current);
            lineage.translated |= layer.translated_content_context();
            lineage.in_space |= layer.graphics_layer().space.is_some();
            record = store.parent(current);
        }
        lineage
    }
}

#[derive(Clone, Copy)]
struct ParentPass {
    inherited: Inherited,
    in_space: bool,
}

impl ParentPass {
    fn of(store: &SceneStore, lineage: &Lineage) -> Self {
        let parent = store.layer(lineage.children.record());
        Self {
            inherited: Inherited {
                motion_context_animated: parent.motion_context_animated(),
                translated_content_context: lineage.translated,
                parent_content_offset: parent.content_offset(),
            },
            in_space: lineage.in_space,
        }
    }

    // What a child the parent lays out lowers with, `children` being where
    // the parent's children lie: `None` for a child that publishes no window
    // geometry.
    fn lower_context(self, children: Option<AbsOrigin>) -> LowerContext {
        LowerContext {
            inherited: self.inherited,
            parent_abs: children,
        }
    }
}

fn update_dirty_layer(
    applier: &mut MemoryApplier,
    store: &mut SceneStore,
    (layer, node_id, kind): (RecordId, NodeId, NodeUpdate),
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
    (pass, lineage): (ParentPass, &Lineage),
) -> Option<GraphChanges> {
    if kind == NodeUpdate::Draws
        && redraw_retained_layer(applier, store, layer, Level::Child, pass.inherited)
    {
        return Some(GraphChanges::default());
    }
    if let Some(changes) = try_update_retained_layer(
        applier,
        store,
        layer,
        dirty_nodes,
        kind,
        Level::Child,
        TranslateAncestorContext {
            inherited: pass.inherited,
            parent_abs: ParentOrigin::Beneath(&lineage.children),
        },
    ) {
        return Some(changes);
    }
    // Nodes that leave this subtree are gone from the scene: nothing
    // remains to update for them, and a dirty one would otherwise go
    // unmatched and rebuild the whole scene.
    remove_dirty_descendants(store, layer, dirty_nodes);
    let context = pass.lower_context(Some(*lineage.children.read(store)));
    let hit_graph_dirty = rebuild_tracking_hits(store, layer, |store, layer| {
        release_for_rebuild(store, layer);
        lend_placed_node_data(applier, node_id, Level::Child, |data, applier| {
            write_node_layer(applier, store, node_id, &data, context, layer);
        })
        .is_some()
    })?;
    remove_dirty_descendants(store, layer, dirty_nodes);
    store.note_content_change(layer);
    Some(GraphChanges::hits(hit_graph_dirty))
}

fn forget_dirty_subtree(
    store: &SceneStore,
    record: RecordId,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) {
    if let Some(node_id) = layer_identity(store.layer(record)) {
        dirty_nodes.remove(&node_id);
    }
    remove_dirty_descendants(store, record, dirty_nodes);
}

// Takes the node of `item`, an item of a record, and every node beneath it
// out of `dirty_nodes`.
pub(super) fn forget_dirty_node(
    store: &SceneStore,
    item: Item,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) {
    if let Some(record) = item.as_child() {
        forget_dirty_subtree(store, record, dirty_nodes);
    }
}

pub(super) fn remove_dirty_descendants(
    store: &SceneStore,
    record: RecordId,
    dirty_nodes: &mut HashMap<NodeId, NodeUpdate>,
) {
    for leaf in store.owned_leaves(record) {
        dirty_nodes.remove(&leaf.node_id());
    }
    for child in store.layer(record).children() {
        if let Some(node_id) = child.node_id() {
            dirty_nodes.remove(&node_id);
        }
        remove_dirty_descendants(store, child.id(), dirty_nodes);
    }
}
