//! The parents a composer composes under: which children each held before the
//! pass, which it composed, and how those join it.

use crate::NodeId;

// The most child ids an emptied stack keeps room for.
const SPARE_CHILD_IDS: usize = 4096;

pub(crate) struct ParentFrame {
    pub(crate) id: NodeId,
    // Where the children the node held when the frame opened start in
    // `ParentStack::children`, and where those the pass composed do.
    held_start: usize,
    composed_start: usize,
    pub(crate) attach_mode: ParentAttachMode,
    pub(crate) synthetic_root: bool,
    // The node the pass made last under the frame: a push of it as a parent
    // opens a made frame.
    pub(crate) last_made: Option<NodeId>,
}

#[derive(Clone, Copy)]
pub(crate) enum InitialParentFrame {
    SyntheticRoot,
    RealParent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ParentAttachMode {
    ImmediateAppend,
    DeferredSync,
    // The frame's node is one the pass made, as is each child so far: each
    // child mounts under it as it is made, and the children join it when
    // the frame closes, with no command and no sync of its list.
    Made,
}

// How a node the pass did not make joins the frame on top.
#[derive(Clone, Copy)]
pub(crate) struct KeptChild {
    pub(crate) attach_mode: ParentAttachMode,
    // The parent held it in the same place: it is attached already.
    pub(crate) attached_before: bool,
}

#[derive(Default)]
pub(crate) struct ParentStack {
    frames: Vec<ParentFrame>,
    // The children of each frame in turn, first those its node held, then
    // those the pass composed. Only the frame on top gets more, so one list
    // serves all, and a frame's lists take no blocks of their own.
    children: Vec<NodeId>,
}

impl ParentStack {
    // Opens the frame of `id`, which lists no children yet.
    pub(crate) fn push(&mut self, id: NodeId, attach_mode: ParentAttachMode) -> TopFrame<'_> {
        let start = self.children.len();
        TopFrame {
            frame: self.frames.push_mut(ParentFrame {
                id,
                held_start: start,
                composed_start: start,
                attach_mode,
                synthetic_root: false,
                last_made: None,
            }),
            children: &mut self.children,
        }
    }

    // Starts the stack of a pass with the frame of its top-level nodes,
    // which go under `root`.
    pub(super) fn restart(&mut self, root: Option<NodeId>, initial: InitialParentFrame) {
        self.clear();
        if let Some(root) = root {
            let top = self.push(root, ParentAttachMode::DeferredSync);
            top.frame.synthetic_root = matches!(initial, InitialParentFrame::SyntheticRoot);
        }
    }

    pub(crate) fn top(&self) -> Option<&ParentFrame> {
        self.frames.last()
    }

    pub(crate) fn top_mut(&mut self) -> Option<TopFrame<'_>> {
        let frame = self.frames.last_mut()?;
        Some(TopFrame {
            frame,
            children: &mut self.children,
        })
    }

    pub(crate) fn pop(&mut self) {
        if let Some(frame) = self.frames.pop() {
            self.children.truncate(frame.held_start);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.frames.clear();
        self.children.clear();
        self.children.shrink_to(SPARE_CHILD_IDS);
    }

    pub(super) fn capacity(&self) -> usize {
        self.frames.capacity()
    }
}

// The frame on top of a stack, with its children.
pub(crate) struct TopFrame<'a> {
    pub(crate) frame: &'a mut ParentFrame,
    children: &'a mut Vec<NodeId>,
}

impl TopFrame<'_> {
    // The children the frame's node held when the frame opened.
    pub(crate) fn held(&self) -> &[NodeId] {
        &self.children[self.frame.held_start..self.frame.composed_start]
    }

    // The children the pass composed under the frame so far.
    pub(crate) fn composed(&self) -> &[NodeId] {
        &self.children[self.frame.composed_start..]
    }

    // Lists `id` as the next child the frame's node holds, before the pass
    // composes any.
    pub(crate) fn hold_child(&mut self, id: NodeId) {
        self.children.push(id);
        self.frame.composed_start = self.children.len();
    }

    // Joins `id`, a node the pass made.
    pub(crate) fn join_made_child(&mut self, id: NodeId) {
        self.children.push(id);
    }

    // Joins `id`, a node the pass did not make.
    pub(crate) fn join_kept_child(&mut self, id: NodeId) -> KeptChild {
        // The children of a frame the pass made are no longer all made: the
        // frame syncs them as a kept node's frame does.
        if self.frame.attach_mode == ParentAttachMode::Made {
            self.frame.attach_mode = ParentAttachMode::DeferredSync;
        }
        let attach_mode = self.frame.attach_mode;
        let attached_before = self.held().get(self.composed().len()) == Some(&id);
        if attach_mode == ParentAttachMode::DeferredSync {
            self.children.push(id);
        }
        KeptChild {
            attach_mode,
            attached_before,
        }
    }
}
