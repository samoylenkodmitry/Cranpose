// Safe chunked slab for plain `TextModifierNode` instances owned by single-node
// modifier chains (`ChainEntries::OneSlab`).

use std::{cell::Ref, fmt};

use cranpose_foundation::NodeHandle;
#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
pub(crate) use native::{
    TextChunk, TextNodeSlab, TextSlabHandle, alloc_slab_text_node_with_handle,
};
#[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
pub(crate) use without_slab::{TextChunk, TextSlabHandle};

use super::TextModifierNode;

#[derive(Clone)]
pub(crate) struct TextPreparedLayoutHandle {
    node: NodeHandle<TextModifierNode>,
}

const _: () = assert!(
    size_of::<TextPreparedLayoutHandle>() <= 8,
    "TextPreparedLayoutHandle stays a thin 8 B handle"
);

impl fmt::Debug for TextPreparedLayoutHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextPreparedLayoutHandle")
            .field("node", &*self.borrow_node())
            .finish()
    }
}

impl TextPreparedLayoutHandle {
    pub(crate) fn from_handle(node: NodeHandle<TextModifierNode>) -> Self {
        Self { node }
    }

    #[inline]
    pub(crate) fn borrow_node(&self) -> Ref<'_, TextModifierNode> {
        self.node.borrow()
    }
}

#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
mod native {
    use std::{
        any::Any,
        cell::{Cell, Ref, RefCell},
        fmt,
        rc::{Rc, Weak},
        sync::Arc,
    };

    use cranpose_foundation::{
        DelegatableNode, ModifierNode, NodeCapabilities, SlabChunk, SlabNode, WeakNodeHandle,
    };

    use super::TextModifierNode;
    use crate::text::{AnnotatedString, RenderString, SharedTextStyle, TextLayoutOptions};

    #[cfg(target_pointer_width = "64")]
    const CHUNK_LEN: usize = 256;
    #[cfg(not(target_pointer_width = "64"))]
    const CHUNK_LEN: usize = 32;

    const _: () = assert!(CHUNK_LEN <= 256, "a slot number fits a `u8`");

    // One bit for each slot that a text gave back, so no list grows while a
    // lazy list scrolls.
    #[derive(Default)]
    struct FreeSlots([Cell<u64>; CHUNK_LEN.div_ceil(64)]);

    impl FreeSlots {
        #[inline]
        fn put(&self, slot: u8) {
            let word = &self.0[usize::from(slot / 64)];
            word.set(word.get() | 1 << (slot % 64));
        }

        fn take(&self) -> Option<u8> {
            for (index, word) in self.0.iter().enumerate() {
                let slots = word.get();
                if slots != 0 {
                    word.set(slots & (slots - 1));
                    return u8::try_from(index * 64 + slots.trailing_zeros() as usize).ok();
                }
            }
            None
        }

        fn is_empty(&self) -> bool {
            self.0.iter().all(|word| word.get() == 0)
        }

        fn clear(&self) {
            for word in &self.0 {
                word.set(0);
            }
        }
    }

    pub(crate) struct TextChunk {
        slots: Box<[RefCell<TextModifierNode>; CHUNK_LEN]>,
        refs: [Cell<u16>; CHUNK_LEN],
        live: Cell<u16>,
        cursor: Cell<u16>,
        in_partial: Cell<bool>,
        free_slots: FreeSlots,
        empty_text: Arc<RenderString>,
        empty_style: SharedTextStyle,
        self_weak: Weak<Self>,
    }

    impl TextChunk {
        fn new(empty_text: &Arc<RenderString>, empty_style: &SharedTextStyle) -> Rc<Self> {
            TextModifierNode::register_leaf_measure();
            let caps =
                NodeCapabilities::LAYOUT | NodeCapabilities::DRAW | NodeCapabilities::SEMANTICS;
            let mut slots = Vec::with_capacity(CHUNK_LEN);
            for _ in 0..CHUNK_LEN {
                let node = TextModifierNode::empty_slot(empty_text, empty_style);
                node.node_state().set_capabilities(caps);
                slots.push(RefCell::new(node));
            }
            let Ok(slots): Result<Box<[RefCell<TextModifierNode>; CHUNK_LEN]>, _> =
                slots.into_boxed_slice().try_into()
            else {
                unreachable!("chunk slot count matches CHUNK_LEN");
            };
            Rc::new_cyclic(|weak| Self {
                slots,
                refs: std::array::from_fn(|_| Cell::new(0)),
                live: Cell::new(0),
                cursor: Cell::new(0),
                in_partial: Cell::new(false),
                free_slots: FreeSlots::default(),
                empty_text: Arc::clone(empty_text),
                empty_style: empty_style.clone(),
                self_weak: Weak::clone(weak),
            })
        }

        #[inline]
        pub(crate) fn borrow_from_slab(slab: &SlabNode) -> Option<&Self> {
            let any: &dyn Any = &**slab.chunk();
            any.downcast_ref::<Self>()
        }

        #[inline]
        fn upgrade_rc(&self) -> Option<Rc<Self>> {
            self.self_weak.upgrade()
        }

        #[inline]
        fn from_slab_node(slab: &SlabNode) -> Option<Rc<Self>> {
            Self::borrow_from_slab(slab)?.upgrade_rc()
        }

        #[inline]
        fn slot_cell(&self, slot: u8) -> &RefCell<dyn ModifierNode> {
            &self.slots[usize::from(slot)]
        }

        #[inline]
        fn inc_slot_ref(&self, slot: u8) {
            let cell = &self.refs[usize::from(slot)];
            let next = cell
                .get()
                .checked_add(1)
                .expect("slab slot refcount overflow");
            cell.set(next);
        }

        #[inline]
        fn dec_slot_ref(&self, slot: u8) {
            let cell = &self.refs[usize::from(slot)];
            let prev = cell.get();
            debug_assert!(prev > 0, "slab slot refcount underflow");
            let next = prev.saturating_sub(1);
            cell.set(next);
            if next != 0 {
                return;
            }
            self.release_slot(slot);
        }

        #[inline]
        pub(crate) fn borrow_slot(&self, slot: u8) -> Ref<'_, TextModifierNode> {
            self.slots[usize::from(slot)].borrow()
        }

        #[inline]
        fn try_borrow_slot(
            &self,
            slot: u8,
        ) -> Result<Ref<'_, TextModifierNode>, std::cell::BorrowError> {
            self.slots[usize::from(slot)].try_borrow()
        }

        #[inline]
        fn init_slot_with_handle(
            self: Rc<Self>,
            slot: u8,
            text: AnnotatedString,
            style: SharedTextStyle,
            options: TextLayoutOptions,
            density_id: u16,
        ) -> (SlabNode, TextSlabHandle) {
            let idx = usize::from(slot);
            self.live.set(self.live.get() + 1);
            self.refs[idx].set(2);
            {
                let mut node = self.slots[idx].borrow_mut();
                node.init_in_empty_slot(text, style, options, density_id);
            }
            let slab = SlabNode::new(Rc::clone(&self) as Rc<dyn SlabChunk>, slot);
            (slab, TextSlabHandle { chunk: self, slot })
        }

        fn reset_slot(&self, slot: u8) {
            let mut node = self.slots[usize::from(slot)].borrow_mut();
            node.reset_to_empty(&self.empty_text, &self.empty_style);
            node.node_state().set_capabilities(
                NodeCapabilities::LAYOUT | NodeCapabilities::DRAW | NodeCapabilities::SEMANTICS,
            );
        }

        #[inline(never)]
        fn release_slot(&self, slot: u8) {
            let remaining = self.live.get().saturating_sub(1);
            self.live.set(remaining);
            if remaining == 0 {
                self.cursor.set(0);
                // When the dropping handle holds the sole remaining `Rc<TextChunk>`,
                // the chunk drops immediately after this returns, so resetting the
                // final slot would only churn sentinel refcounts before destruction.
                if self.self_weak.strong_count() <= 1 {
                    return;
                }
                self.reset_slot(slot);
                self.free_slots.clear();
                return;
            }
            self.reset_slot(slot);
            self.free_slots.put(slot);
            if !self.in_partial.get() {
                let weak = Weak::clone(&self.self_weak);
                let _: Option<()> = crate::thread_state::try_with(|state| {
                    if let Ok(mut slab) = state.text_node_slab.try_borrow_mut() {
                        slab.note_partial(self, weak);
                    }
                });
            }
        }
    }

    impl SlabChunk for TextChunk {
        #[inline]
        fn cell(&self, slot: u8) -> &RefCell<dyn ModifierNode> {
            self.slot_cell(slot)
        }

        #[inline]
        fn inc_ref(&self, slot: u8) {
            self.inc_slot_ref(slot);
        }

        #[inline]
        fn dec_ref(&self, slot: u8) {
            self.dec_slot_ref(slot);
        }

        #[inline]
        fn visit_node_state(
            &self,
            slot: u8,
            node_type: std::any::TypeId,
            visit: fn(&cranpose_foundation::NodeState),
        ) -> bool {
            if node_type != std::any::TypeId::of::<TextModifierNode>() {
                return false;
            }
            visit(self.slots[usize::from(slot)].borrow().node_state());
            true
        }

        #[inline]
        fn attach_node_state(
            &self,
            slot: u8,
            node_type: std::any::TypeId,
            token: cranpose_foundation::SlabAttachToken,
        ) -> bool {
            if node_type != std::any::TypeId::of::<TextModifierNode>() {
                return false;
            }
            token.attach(self.slots[usize::from(slot)].borrow().node_state());
            true
        }

        #[cold]
        #[inline(never)]
        fn promote_to_rc(&self, slot: u8) -> Rc<RefCell<dyn ModifierNode>> {
            let idx = usize::from(slot);
            let shared_elsewhere = self.refs[idx].get() > 1;
            let replacement = if shared_elsewhere {
                self.slots[idx].borrow().snapshot_clone()
            } else {
                TextModifierNode::empty_slot(&self.empty_text, &self.empty_style)
            };
            let mut live_node = std::mem::replace(&mut *self.slots[idx].borrow_mut(), replacement);
            let rc: Rc<RefCell<TextModifierNode>> = Rc::new_cyclic(|weak| {
                live_node.set_self_handle(WeakNodeHandle::from_weak(Weak::clone(weak)));
                RefCell::new(live_node)
            });
            rc
        }
    }

    // Thread-local bump/recycle allocator for slab-backed `TextModifierNode` slots.
    pub(crate) struct TextNodeSlab {
        active: Option<Rc<TextChunk>>,
        partial: Vec<Weak<TextChunk>>,
        empty_text: Option<Arc<RenderString>>,
        empty_style: Option<SharedTextStyle>,
    }

    impl TextNodeSlab {
        pub(crate) const fn new() -> Self {
            Self {
                active: None,
                partial: Vec::new(),
                empty_text: None,
                empty_style: None,
            }
        }

        fn empty_sentinels(&mut self) -> (&Arc<RenderString>, &SharedTextStyle) {
            let text = self
                .empty_text
                .get_or_insert_with(|| Arc::new(RenderString::default()));
            let style = self
                .empty_style
                .get_or_insert_with(SharedTextStyle::default);
            (text, style)
        }

        fn note_partial(&mut self, chunk: &TextChunk, weak: Weak<TextChunk>) {
            if let Some(active) = &self.active
                && std::ptr::eq(chunk, Rc::as_ptr(active))
            {
                return;
            }
            if !chunk.in_partial.replace(true) {
                self.partial.push(weak);
            }
        }

        #[inline]
        #[expect(
            clippy::cast_possible_truncation,
            reason = "CHUNK_LEN is asserted <= 256 so idx < CHUNK_LEN fits u8"
        )]
        fn reserve_slot(&mut self) -> (Rc<TextChunk>, u8) {
            if let Some(active) = &self.active {
                let idx = active.cursor.get();
                if usize::from(idx) < CHUNK_LEN {
                    active.cursor.set(idx + 1);
                    return (Rc::clone(active), idx as u8);
                }
            }
            self.reserve_slot_slow()
        }

        #[cold]
        #[inline(never)]
        fn reserve_slot_slow(&mut self) -> (Rc<TextChunk>, u8) {
            if let Some(active) = &self.active
                && let Some(slot) = active.free_slots.take()
            {
                return (Rc::clone(active), slot);
            }
            while let Some(weak) = self.partial.pop() {
                let Some(chunk) = weak.upgrade() else {
                    continue;
                };
                chunk.in_partial.set(false);
                let idx = chunk.cursor.get();
                if usize::from(idx) < CHUNK_LEN
                    && let Ok(slot) = u8::try_from(idx)
                {
                    chunk.cursor.set(idx + 1);
                    self.active = Some(Rc::clone(&chunk));
                    return (chunk, slot);
                }
                if let Some(slot) = chunk.free_slots.take() {
                    if !chunk.free_slots.is_empty() {
                        chunk.in_partial.set(true);
                        self.partial.push(weak);
                    }
                    return (chunk, slot);
                }
            }
            let (empty_text, empty_style) = self.empty_sentinels();
            let chunk = TextChunk::new(empty_text, empty_style);
            chunk.cursor.set(1);
            self.active = Some(Rc::clone(&chunk));
            (chunk, 0)
        }
    }

    #[inline]
    pub(crate) fn alloc_slab_text_node_with_handle(
        text: crate::widgets::StaticText,
        style: SharedTextStyle,
        options: TextLayoutOptions,
        density_id: u16,
    ) -> (SlabNode, TextSlabHandle) {
        let (text, chunk, slot) = crate::thread_state::with(|state| {
            let text = {
                let stack = state.app_context_stack.borrow();
                text.into_annotated_in_initial(stack.last().map(Rc::as_ref))
            };
            let (chunk, slot) = state.text_node_slab.borrow_mut().reserve_slot();
            (text, chunk, slot)
        });
        chunk.init_slot_with_handle(slot, text, style, options, density_id)
    }

    pub(crate) struct TextSlabHandle {
        chunk: Rc<TextChunk>,
        slot: u8,
    }

    const _: () = assert!(
        size_of::<TextSlabHandle>() <= 16,
        "TextSlabHandle stays at most 16 B"
    );

    impl TextSlabHandle {
        pub(crate) fn from_slab_node(slab: &SlabNode) -> Option<Self> {
            let chunk = TextChunk::from_slab_node(slab)?;
            let slot = slab.slot();
            chunk.inc_slot_ref(slot);
            Some(Self { chunk, slot })
        }

        #[inline]
        pub(crate) fn matches_slab(&self, slab: &SlabNode) -> bool {
            self.slot == slab.slot()
                && TextChunk::borrow_from_slab(slab)
                    .is_some_and(|chunk| std::ptr::eq(Rc::as_ptr(&self.chunk), chunk))
        }

        #[inline]
        pub(crate) fn slot_cell(&self) -> &RefCell<dyn ModifierNode> {
            self.chunk.slot_cell(self.slot)
        }

        #[inline]
        pub(crate) fn borrow_node(&self) -> Ref<'_, TextModifierNode> {
            self.chunk.borrow_slot(self.slot)
        }

        #[inline]
        pub(crate) fn try_borrow_node(
            &self,
        ) -> Result<Ref<'_, TextModifierNode>, std::cell::BorrowError> {
            self.chunk.try_borrow_slot(self.slot)
        }
    }

    impl Clone for TextSlabHandle {
        #[inline]
        fn clone(&self) -> Self {
            self.chunk.inc_slot_ref(self.slot);
            Self {
                chunk: Rc::clone(&self.chunk),
                slot: self.slot,
            }
        }
    }

    impl Drop for TextSlabHandle {
        #[inline]
        fn drop(&mut self) {
            self.chunk.dec_slot_ref(self.slot);
        }
    }

    impl fmt::Debug for TextSlabHandle {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("TextSlabHandle")
                .field("slot", &self.slot)
                .field("node", &*self.borrow_node())
                .finish()
        }
    }
}

#[cfg(any(target_arch = "wasm32", target_os = "espidf"))]
mod without_slab {
    use std::{
        cell::{Ref, RefCell},
        fmt,
    };

    use cranpose_foundation::{ModifierNode, SlabNode};

    use super::TextModifierNode;

    enum Never {}

    pub(crate) struct TextChunk(Never);

    impl TextChunk {
        #[inline]
        pub(crate) fn borrow_from_slab(_slab: &SlabNode) -> Option<&Self> {
            None
        }

        #[inline]
        pub(crate) fn borrow_slot(&self, _slot: u8) -> Ref<'_, TextModifierNode> {
            match self.0 {}
        }
    }

    pub(crate) struct TextSlabHandle(Never);

    impl TextSlabHandle {
        #[inline]
        pub(crate) fn from_slab_node(_slab: &SlabNode) -> Option<Self> {
            None
        }

        #[inline]
        pub(crate) fn matches_slab(&self, _slab: &SlabNode) -> bool {
            match self.0 {}
        }

        #[inline]
        pub(crate) fn slot_cell(&self) -> &RefCell<dyn ModifierNode> {
            match self.0 {}
        }

        #[inline]
        pub(crate) fn borrow_node(&self) -> Ref<'_, TextModifierNode> {
            match self.0 {}
        }

        #[inline]
        pub(crate) fn try_borrow_node(
            &self,
        ) -> Result<Ref<'_, TextModifierNode>, std::cell::BorrowError> {
            match self.0 {}
        }
    }

    impl Clone for TextSlabHandle {
        #[inline]
        fn clone(&self) -> Self {
            match self.0 {}
        }
    }

    impl fmt::Debug for TextSlabHandle {
        fn fmt(&self, _f: &mut fmt::Formatter<'_>) -> fmt::Result {
            match self.0 {}
        }
    }
}
