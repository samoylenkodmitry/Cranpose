//! The children that a node's last measure placed, in its order, each with
//! what the measure kept of it in the child's record.

use cranpose_core::{Applier, MemoryApplier, NodeError, NodeId};

use super::{MeasuredNode, live_layout_node::read_live_layout_node};
use crate::{
    modifier::Point,
    subcompose_layout::SubcomposeLayoutNode,
    thread_state,
    widgets::nodes::{
        ChildSpan, LayoutNode, LayoutReadGuard, PartsRef, debug_assert_layout_read_guard,
    },
};

// What reading one index of a layout parent's bound child span found:
// `Stale` means the parent retired, its child span changed, or the child at
// `index` retired or moved to another parent (which invalidates a kept walk
// instead of ending it early).
pub(super) enum ListedChild {
    Child(NodeId, Option<Point>),
    Stale,
    End,
}

// A layout node lists its children in its child span; a subcompose node
// lists the children its last measure placed.
pub(super) enum PlacedChildren {
    Layout {
        parts: PartsRef,
        expected_span: Option<ChildSpan>,
    },
    Subcompose(NodeId),
    Leaf,
}

impl PlacedChildren {
    pub(super) fn layout(parts: PartsRef) -> Self {
        let expected_span = parts.child_span();
        Self::Layout {
            parts,
            expected_span,
        }
    }

    pub(super) fn of(applier: &mut MemoryApplier, node_id: NodeId) -> Self {
        let Ok(node) = applier.get_mut(node_id) else {
            return Self::Leaf;
        };
        let any = node.as_any_mut();
        if let Some(layout) = any.downcast_ref::<LayoutNode>() {
            return Self::layout(layout.parts_ref());
        }
        if any.downcast_ref::<SubcomposeLayoutNode>().is_some() {
            return Self::Subcompose(node_id);
        }
        Self::Leaf
    }

    // How many children the list holds, placed or not.
    pub(super) fn len(&self, applier: &mut MemoryApplier) -> usize {
        match self {
            Self::Layout {
                parts,
                expected_span,
            } => {
                debug_assert_layout_read_guard();
                if !parts.is_live() || parts.child_span() != *expected_span {
                    return 0;
                }
                let Some(span) = *expected_span else {
                    return 0;
                };
                thread_state::with_state(|state| state.child_spans.borrow().len(span))
            }
            Self::Subcompose(node_id) => applier
                .with_node::<SubcomposeLayoutNode, _>(*node_id, |node| {
                    node.with_active_children(<[NodeId]>::len)
                })
                .unwrap_or_default(),
            Self::Leaf => 0,
        }
    }

    // The child at `index`, with where the last measure placed it: `None`
    // there for a child the measure did not place. A subcompose node placed
    // each of its children; one of another kind, which keeps no record,
    // reads as placed at the origin. `End` past the last child.
    pub(super) fn get(
        &self,
        applier: &mut MemoryApplier,
        index: usize,
    ) -> Result<ListedChild, NodeError> {
        match self {
            Self::Layout {
                parts,
                expected_span,
            } => Ok(Self::listed(parts, *expected_span, index)),
            Self::Subcompose(node_id) => {
                let found = applier
                    .with_node::<SubcomposeLayoutNode, _>(*node_id, |node| {
                        let child =
                            node.with_active_children(|children| children.get(index).copied())?;
                        Some((child, node.content_offset()))
                    })
                    .ok()
                    .flatten();
                let Some((child, parent_content_offset)) = found else {
                    return Ok(ListedChild::End);
                };
                let kept = read_live_layout_node(applier, child, |node| {
                    node.in_parent(parent_content_offset)
                })?;
                Ok(ListedChild::Child(
                    child,
                    Some(kept.flatten().unwrap_or_default()),
                ))
            }
            Self::Leaf => Ok(ListedChild::End),
        }
    }

    // The child at `index` as `get` reads it, for a layout node, which
    // lists its children itself, so a walk takes and flushes no applier
    // borrow for each child; `None` for a node of another kind, which `get`
    // reads through the applier.
    pub(super) fn listed_child(&self, index: usize) -> Option<ListedChild> {
        match self {
            Self::Layout {
                parts,
                expected_span,
            } => Some(Self::listed(parts, *expected_span, index)),
            Self::Subcompose(_) | Self::Leaf => None,
        }
    }

    fn listed(parts: &PartsRef, expected_span: Option<ChildSpan>, index: usize) -> ListedChild {
        debug_assert_layout_read_guard();
        if !parts.is_live() || parts.child_span() != expected_span {
            return ListedChild::Stale;
        }
        let Some(span) = expected_span else {
            return ListedChild::End;
        };
        let parent_handle = parts.handle();
        let parent_content_offset = parts.parts().layout_state().content_offset(parts.index());
        thread_state::with_state(|state| {
            let pool = state.child_spans.borrow();
            let Some(child_handle) = pool.get(span, index) else {
                return ListedChild::End;
            };
            let slab = state.parts_slab.borrow();
            let Some(child_slot) = slab.live_slot(child_handle) else {
                return ListedChild::Stale;
            };
            let child_parts = &child_slot.parts;
            let record = child_parts.record();
            if record.parent() != Some(parent_handle) {
                return ListedChild::Stale;
            }
            ListedChild::Child(
                record.child_id(),
                record.in_parent_offset_from(parent_content_offset, child_parts),
            )
        })
    }

    // Runs `visit` on each placed child in order, with where the measure
    // placed it and the measurement it holds in its cache: a leaf of no size
    // for a child that holds none, as a node of another kind measures.
    pub(super) fn visit(
        &self,
        applier: &mut MemoryApplier,
        mut visit: impl FnMut(&mut MemoryApplier, NodeId, Point, &MeasuredNode) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let _guard = LayoutReadGuard::enter();
        let mut index = 0;
        while let ListedChild::Child(child, offset) = self.get(applier, index)? {
            index += 1;
            let Some(offset) = offset else {
                continue;
            };
            let held = read_live_layout_node(applier, child, |node| node.held_measurement())
                .ok()
                .flatten()
                .flatten();
            match held {
                Some(held) => visit(applier, child, offset, &held)?,
                None => visit(applier, child, offset, &MeasuredNode::default())?,
            }
        }
        Ok(())
    }
}
