//! The parents a composer composes under: which children each held before the
//! pass, which it composed, and how those join it.

use crate::NodeId;

// The child ids that a spare stack has room for after one larger pass.
const SPARE_CHILD_IDS: usize = 1024;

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
    // The most ids that `children` held at once in this pass, and in the one
    // before it.
    most_children: usize,
    most_children_before: usize,
}

// The list of a stack while the node of its next frame adds the children that
// it holds: nothing borrows the stack as the node lists them.
pub(crate) struct LentChildren {
    ids: Vec<NodeId>,
    held_start: usize,
}

impl LentChildren {
    // Lists `id` as the next child that the node holds.
    pub(crate) fn hold(&mut self, id: NodeId) {
        self.ids.push(id);
    }

    pub(crate) fn holds_any(&self) -> bool {
        self.ids.len() > self.held_start
    }
}

impl ParentStack {
    // Lends the list for the children of the next frame's node. `push_holding`
    // gives it back.
    pub(crate) fn lend_children(&mut self) -> LentChildren {
        LentChildren {
            held_start: self.children.len(),
            ids: std::mem::take(&mut self.children),
        }
    }

    // Opens the frame of `id`, whose node holds the children it added to
    // `lent`.
    pub(crate) fn push_holding(
        &mut self,
        id: NodeId,
        attach_mode: ParentAttachMode,
        lent: LentChildren,
    ) {
        self.children = lent.ids;
        self.open(id, attach_mode, lent.held_start);
    }

    // Opens the frame of `id`, which lists no children yet.
    pub(crate) fn push(&mut self, id: NodeId, attach_mode: ParentAttachMode) -> TopFrame<'_> {
        self.open(id, attach_mode, self.children.len())
    }

    fn open(
        &mut self,
        id: NodeId,
        attach_mode: ParentAttachMode,
        held_start: usize,
    ) -> TopFrame<'_> {
        TopFrame {
            frame: self.frames.push_mut(ParentFrame {
                id,
                held_start,
                composed_start: self.children.len(),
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

    // The frame on top, the children its node held when it opened and those the
    // pass composed under it since.
    #[inline]
    pub(crate) fn top_with_children(&self) -> Option<(&ParentFrame, &[NodeId], &[NodeId])> {
        let frame = self.frames.last()?;
        let (held, composed) =
            self.children[frame.held_start..].split_at(frame.composed_start - frame.held_start);
        Some((frame, held, composed))
    }

    #[inline]
    pub(crate) fn top_made_parent(&self) -> Option<NodeId> {
        self.frames
            .last()
            .filter(|frame| frame.attach_mode == ParentAttachMode::Made)
            .map(|frame| frame.id)
    }

    #[inline]
    pub(crate) fn record_made_child(&mut self, parent: NodeId, id: NodeId) -> bool {
        if let Some(frame) = self.frames.last_mut()
            && frame.id == parent
            && frame.attach_mode == ParentAttachMode::Made
        {
            frame.last_made = Some(id);
            self.children.push(id);
            return true;
        }
        false
    }

    #[inline]
    pub(crate) fn try_push_made(&mut self, id: NodeId) -> bool {
        let made = self
            .frames
            .last_mut()
            .is_some_and(|frame| frame.last_made.take() == Some(id));
        if made {
            let composed_start = self.children.len();
            self.frames.push(ParentFrame {
                id,
                held_start: composed_start,
                composed_start,
                attach_mode: ParentAttachMode::Made,
                synthetic_root: false,
                last_made: None,
            });
        }
        made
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
            self.most_children = self.most_children.max(self.children.len());
            self.children.truncate(frame.held_start);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.frames.clear();
        self.children.clear();
    }

    // Empties the stack for the next pass. The list keeps the room that two
    // passes in a row filled. That of one alone goes, such as a first
    // composition's.
    pub(super) fn spare(&mut self) {
        self.clear();
        let most = std::mem::take(&mut self.most_children);
        let filled_twice = std::mem::replace(&mut self.most_children_before, most).min(most);
        self.children.shrink_to(filled_twice.max(SPARE_CHILD_IDS));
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
    fn held(&self) -> &[NodeId] {
        &self.children[self.frame.held_start..self.frame.composed_start]
    }

    // The children the pass composed under the frame so far.
    fn composed(&self) -> &[NodeId] {
        &self.children[self.frame.composed_start..]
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
