// The baselines of measured content, worked out when somebody reads them, as
// in Compose.

use std::rc::{Rc, Weak};

use cranpose_core::{MemoryApplier, NodeId};
use cranpose_ui_layout::{AlignmentLines, Placement};

use super::{
    LayoutBuilderState,
    layout_child_measure_state::ChildPlacements,
    live_layout_node::{LiveLayoutNode, live_layout_node},
    measured_node::MeasuredNode,
};
use crate::{modifier::Point, widgets::nodes::LayoutParts};

// Where the children of a chain that measures stand in the content of its
// measure policy.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ChildrenStand {
    // Measured in this pass and not placed yet: at the placements.
    #[default]
    AtPlacements,
    // Where the last measure placed them.
    AsBefore,
}

// The content of a modifier chain that measures.
#[derive(Default)]
struct ChainContent {
    node: NodeId,
    placements: Vec<Placement>,
    children: ChildrenStand,
    // What the links that measured so far gave themselves, from the measure
    // policy out.
    own: AlignmentLines,
    // From the content of the measure policy to the edge of the last of them.
    offset: f32,
}

// The modifier chains that measure, each one in a child of the one before.
#[derive(Default)]
pub(super) struct OpenChains {
    // The first `open` of them measure. The others wait for the next measure:
    // no content moves in memory.
    contents: Vec<ChainContent>,
    open: usize,
}

impl OpenChains {
    fn enter(&mut self, node: NodeId, placements: &mut Vec<Placement>) {
        if self.open == self.contents.len() {
            self.contents.push(ChainContent::default());
        }
        let content = &mut self.contents[self.open];
        self.open += 1;
        content.node = node;
        content.own = AlignmentLines::default();
        content.offset = 0.0;
        std::mem::swap(&mut content.placements, placements);
    }

    // Gives what the links of the innermost chain gave themselves.
    fn leave(&mut self, placements: &mut Vec<Placement>) -> AlignmentLines {
        self.open -= 1;
        let content = &mut self.contents[self.open];
        std::mem::swap(&mut content.placements, placements);
        content.own
    }

    // A pass that ended early, by a panic, leaves chains open.
    pub(super) fn close(&mut self) {
        self.open = 0;
    }

    fn innermost(&mut self) -> Option<&mut ChainContent> {
        self.contents[..self.open].last_mut()
    }

    // The baselines of the innermost chain's content at its outer edge.
    fn lines(&mut self, applier: &MemoryApplier) -> AlignmentLines {
        let Some(content) = self.innermost() else {
            return AlignmentLines::default();
        };
        let mut lines = AlignmentLines::default();
        if let Some(node) = live_layout_node(applier, content.node) {
            let mut placements = ChildPlacements::new(&content.placements);
            node.for_each_child(|child_id| {
                let Some(child) = live_layout_node(applier, child_id) else {
                    return;
                };
                let y = match content.children {
                    ChildrenStand::AtPlacements => child
                        .parts()
                        .record()
                        .measured_this_pass()
                        .then(|| placements.of(child_id))
                        .flatten()
                        .map(|placement| placement.y),
                    ChildrenStand::AsBefore => child
                        .is_placed()
                        .then(|| child.in_parent(Point::default()))
                        .flatten()
                        .map(|at| at.y),
                };
                if let Some(y) = y {
                    lines.merge(lines_of(applier, &child).translated(y));
                }
            });
        }
        lines.translated(content.offset).with_overrides(content.own)
    }
}

// Makes a layout pass the one whose nodes a read of baselines reaches.
pub(super) struct ReadPass {
    outer: Weak<LayoutBuilderState>,
}

impl ReadPass {
    pub(super) fn enter(pass: &Rc<LayoutBuilderState>) -> Self {
        let pass = Rc::downgrade(pass);
        Self {
            outer: crate::thread_state::with(|state| state.layout_pass.replace(pass)),
        }
    }
}

impl Drop for ReadPass {
    fn drop(&mut self) {
        let outer = std::mem::take(&mut self.outer);
        let _: Option<()> = crate::thread_state::try_with(|state| {
            state.layout_pass.replace(outer);
        });
    }
}

fn read_in_pass(
    read: impl FnOnce(&LayoutBuilderState, &MemoryApplier) -> AlignmentLines,
) -> AlignmentLines {
    let pass = crate::thread_state::with(|state| state.layout_pass.borrow().upgrade());
    pass.map_or_default(|pass| {
        pass.applier
            .try_borrow()
            .map_or_default(|applier| read(&pass, &applier))
    })
}

// The baselines of the node `node_id`, which its parent measured.
#[cold]
pub(in crate::layout) fn lines_of_node(node_id: NodeId) -> AlignmentLines {
    read_in_pass(|_, applier| {
        live_layout_node(applier, node_id).map_or_default(|node| lines_of(applier, &node))
    })
}

// The baselines of what the innermost open modifier chain measured last.
#[cold]
pub(super) fn lines_of_chain_content(_: NodeId) -> AlignmentLines {
    read_in_pass(|pass, applier| pass.frame_arena.borrow_mut().open_chains.lines(applier))
}

// The baselines of a measured node, whose cache holds all of them from the
// first read on.
fn lines_of(applier: &MemoryApplier, node: &LiveLayoutNode<'_>) -> AlignmentLines {
    let parts = node.parts();
    let Some(measured) = parts.held_measurement() else {
        return AlignmentLines::default();
    };
    if parts.cache().holds_all_lines() {
        return measured.alignment_lines;
    }
    let lines = with_children(applier, node, &measured);
    parts.hold_all_lines(lines);
    lines
}

// The baselines of `node`, which measured as `measured`: its own ones, and
// those of its placed children in place of the ones that it does not give.
fn with_children(
    applier: &MemoryApplier,
    node: &LiveLayoutNode<'_>,
    measured: &MeasuredNode,
) -> AlignmentLines {
    let own = measured.alignment_lines;
    let gives_both = own.first_baseline().is_some() && own.last_baseline().is_some();
    if gives_both || node.is_window_root() {
        return own;
    }
    let content_offset = node.state().content_offset();
    let mut lines = AlignmentLines::default();
    node.for_each_child(|child_id| {
        if let Some(child) = live_layout_node(applier, child_id)
            && child.is_placed()
            && let Some(Point { y, .. }) = child.in_parent(content_offset)
        {
            lines.merge(lines_of(applier, &child).translated(y));
        }
    });
    lines.translated(measured.offset.y).with_overrides(own)
}

#[expect(
    clippy::multiple_inherent_impl,
    reason = "the reads of baselines in their file"
)]
impl LayoutBuilderState {
    // Adds the baselines of the placed children to those of a node that just
    // measured as `measured`, once somebody has read them.
    #[inline]
    pub(super) fn complete_lines(
        &self,
        node_id: NodeId,
        parts: &LayoutParts,
        measured: &mut MeasuredNode,
    ) {
        if parts.cache().holds_all_lines() {
            measured.alignment_lines = self.lines_with_children(node_id, measured);
        }
    }

    #[cold]
    #[inline(never)]
    fn lines_with_children(&self, node_id: NodeId, measured: &MeasuredNode) -> AlignmentLines {
        self.applier
            .try_borrow()
            .ok()
            .and_then(|applier| {
                let node = live_layout_node(&applier, node_id)?;
                Some(with_children(&applier, &node, measured))
            })
            .unwrap_or(measured.alignment_lines)
    }

    // Runs `measure`, which measures through the modifier chain of `node` and
    // leaves the placements of its children in `placements`. Gives the
    // baselines that the chain gave itself too.
    pub(super) fn with_open_chain<R>(
        &self,
        node: NodeId,
        placements: &mut Vec<Placement>,
        measure: impl FnOnce() -> R,
    ) -> (R, AlignmentLines) {
        self.frame_arena
            .borrow_mut()
            .open_chains
            .enter(node, placements);
        let measured = measure();
        let own = self.frame_arena.borrow_mut().open_chains.leave(placements);
        (measured, own)
    }

    // The empty list of the innermost open chain, for the measure policy to
    // place the children in.
    pub(super) fn take_chain_placements(&self) -> Vec<Placement> {
        let mut arena = self.frame_arena.borrow_mut();
        let content = arena.open_chains.innermost();
        content.map_or_default(|content| std::mem::take(&mut content.placements))
    }

    // Notes what the measure policy of the innermost open chain gave.
    pub(super) fn note_chain_policy(&self, placements: Vec<Placement>, own: AlignmentLines) {
        if let Some(content) = self.frame_arena.borrow_mut().open_chains.innermost() {
            content.placements = placements;
            content.children = ChildrenStand::AtPlacements;
            content.own = own;
            content.offset = 0.0;
        }
    }

    // Notes that the children of the innermost open chain stay where they
    // stand, and the `own` lines that the measure policy gave then.
    pub(super) fn note_kept_policy(&self, own: AlignmentLines) {
        if let Some(content) = self.frame_arena.borrow_mut().open_chains.innermost() {
            content.children = ChildrenStand::AsBefore;
            content.own = own;
            content.offset = 0.0;
        }
    }

    // Notes that the link around those that measured so far gives itself
    // `own`, and that what they gave stands `offset` below its edge.
    pub(super) fn note_chain_link(&self, own: AlignmentLines, offset: f32) {
        if let Some(content) = self.frame_arena.borrow_mut().open_chains.innermost() {
            content.own = content.own.translated(offset).with_overrides(own);
            content.offset += offset;
        }
    }
}
