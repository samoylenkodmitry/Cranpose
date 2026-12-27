// Safe chunked slab for plain `TextModifierNode` instances owned by single-node
// modifier chains (`ChainEntries::OneSlab`).

use std::{cell::Ref, fmt};

use cranpose_foundation::NodeHandle;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use native::{TextChunk, TextNodeSlab, TextSlabHandle, alloc_slab_text_node};
#[cfg(target_arch = "wasm32")]
pub(crate) use wasm_stub::{TextChunk, TextSlabHandle};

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

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::{
        any::Any,
        cell::{Cell, Ref, RefCell},
        fmt,
        rc::{Rc, Weak},
        sync::Arc,
    };

    use cranpose_foundation::{ModifierNode, SlabChunk, SlabNode, WeakNodeHandle};

    use super::TextModifierNode;
    use crate::{
        density::Density,
        text::{AnnotatedString, RenderString, SharedTextStyle, TextLayoutOptions},
    };

    #[cfg(target_pointer_width = "64")]
    const CHUNK_LEN: usize = 256;
    #[cfg(not(target_pointer_width = "64"))]
    const CHUNK_LEN: usize = 32;

    const CHUNK_MASK: usize = CHUNK_LEN - 1;
    const _: () = assert!(CHUNK_LEN.is_power_of_two(), "CHUNK_LEN is a power of two");

    #[inline]
    const fn slot_idx(slot: u8) -> usize {
        (slot as usize) & CHUNK_MASK
    }

    #[cold]
    #[inline(never)]
    fn make_empty_slot_from_tls() -> TextModifierNode {
        crate::thread_state::try_with(|state| state.text_node_slab.borrow_mut().make_empty_slot())
            .unwrap_or_else(|| {
                TextModifierNode::empty_slot(
                    &Arc::new(RenderString::default()),
                    &SharedTextStyle::default(),
                )
            })
    }

    const MAX_PARTIAL_CHUNKS: usize = 8;

    pub(crate) struct TextChunk {
        slots: Box<[RefCell<TextModifierNode>; CHUNK_LEN]>,
        refs: [Cell<u16>; CHUNK_LEN],
        live: Cell<u16>,
        cursor: Cell<u16>,
        free_slots: RefCell<Vec<u8>>,
        self_weak: Weak<Self>,
    }

    impl TextChunk {
        fn new(empty_text: &Arc<RenderString>, empty_style: &SharedTextStyle) -> Rc<Self> {
            let mut slots = Vec::with_capacity(CHUNK_LEN);
            for _ in 0..CHUNK_LEN {
                slots.push(RefCell::new(TextModifierNode::empty_slot(
                    empty_text,
                    empty_style,
                )));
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
                free_slots: RefCell::new(Vec::new()),
                self_weak: Weak::clone(weak),
            })
        }

        #[inline]
        pub(crate) fn borrow_from_slab(slab: &SlabNode) -> Option<&Self> {
            let any: &dyn Any = &**slab.chunk();
            any.downcast_ref::<Self>()
        }

        #[inline]
        pub(crate) fn upgrade_rc(&self) -> Option<Rc<Self>> {
            self.self_weak.upgrade()
        }

        #[inline]
        pub(crate) fn from_slab_node(slab: &SlabNode) -> Option<Rc<Self>> {
            Self::borrow_from_slab(slab)?.upgrade_rc()
        }

        #[inline]
        pub(crate) fn borrow_slot_from_slab(slab: &SlabNode) -> Option<Ref<'_, TextModifierNode>> {
            Some(Self::borrow_from_slab(slab)?.borrow_slot(slab.slot()))
        }

        #[inline]
        pub(crate) fn slot_cell(&self, slot: u8) -> &RefCell<dyn ModifierNode> {
            &self.slots[slot_idx(slot)]
        }

        #[inline]
        pub(crate) fn inc_slot_ref(&self, slot: u8) {
            let cell = &self.refs[slot_idx(slot)];
            let prev = cell.get();
            debug_assert!(prev < u16::MAX, "slab slot refcount overflow");
            cell.set(prev.saturating_add(1));
        }

        #[inline]
        pub(crate) fn dec_slot_ref(&self, slot: u8) {
            let cell = &self.refs[slot_idx(slot)];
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
        fn borrow_slot(&self, slot: u8) -> Ref<'_, TextModifierNode> {
            self.slots[slot_idx(slot)].borrow()
        }

        #[inline]
        fn init_slot(
            self: &Rc<Self>,
            slot: u8,
            text: AnnotatedString,
            style: SharedTextStyle,
            options: TextLayoutOptions,
            density: Density,
        ) -> SlabNode {
            let idx = slot_idx(slot);
            self.live.set(self.live.get() + 1);
            self.refs[idx].set(1);
            self.slots[idx]
                .borrow_mut()
                .init_in_empty_slot(text, style, options, density);
            SlabNode::new(Rc::clone(self) as Rc<dyn SlabChunk>, slot)
        }

        #[inline]
        fn pop_free_slot(&self) -> Option<u8> {
            self.free_slots.borrow_mut().pop()
        }

        #[cold]
        #[inline(never)]
        fn reset_slot(&self, slot: u8) {
            let empty = make_empty_slot_from_tls();
            let old = std::mem::replace(&mut *self.slots[slot_idx(slot)].borrow_mut(), empty);
            drop(old);
        }

        #[cold]
        #[inline(never)]
        fn release_slot(&self, slot: u8) {
            self.reset_slot(slot);
            let remaining = self.live.get().saturating_sub(1);
            self.live.set(remaining);
            if remaining == 0 {
                self.cursor.set(0);
                if let Ok(mut free) = self.free_slots.try_borrow_mut() {
                    free.clear();
                }
                return;
            }
            let became_partial = if let Ok(mut free) = self.free_slots.try_borrow_mut() {
                let was_empty = free.is_empty();
                free.push(slot);
                was_empty
            } else {
                false
            };
            if became_partial {
                let weak = Weak::clone(&self.self_weak);
                let _: Option<()> = crate::thread_state::try_with(|state| {
                    if let Ok(mut slab) = state.text_node_slab.try_borrow_mut() {
                        slab.note_partial(weak);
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

        #[cold]
        #[inline(never)]
        fn promote_to_rc(&self, slot: u8) -> Rc<RefCell<dyn ModifierNode>> {
            let idx = slot_idx(slot);
            let shared_elsewhere = self.refs[idx].get() > 1;
            let replacement = if shared_elsewhere {
                self.slots[idx].borrow().snapshot_clone()
            } else {
                make_empty_slot_from_tls()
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

        fn make_empty_slot(&mut self) -> TextModifierNode {
            let (text, style) = self.empty_sentinels();
            TextModifierNode::empty_slot(text, style)
        }

        fn note_partial(&mut self, chunk: Weak<TextChunk>) {
            if let Some(active) = &self.active
                && Weak::as_ptr(&chunk) == Rc::as_ptr(active)
            {
                return;
            }
            if self.partial.len() < MAX_PARTIAL_CHUNKS {
                self.partial.push(chunk);
            }
        }

        #[inline]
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
                && let Some(slot) = active.pop_free_slot()
            {
                return (Rc::clone(active), slot);
            }
            while let Some(weak) = self.partial.pop() {
                let Some(chunk) = weak.upgrade() else {
                    continue;
                };
                let idx = chunk.cursor.get();
                if usize::from(idx) < CHUNK_LEN {
                    chunk.cursor.set(idx + 1);
                    self.active = Some(Rc::clone(&chunk));
                    return (chunk, idx as u8);
                }
                if let Some(slot) = chunk.pop_free_slot() {
                    if !chunk.free_slots.borrow().is_empty()
                        && self.partial.len() < MAX_PARTIAL_CHUNKS
                    {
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
    pub(crate) fn alloc_slab_text_node(
        text: AnnotatedString,
        style: SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) -> SlabNode {
        let (chunk, slot) =
            crate::thread_state::with(|state| state.text_node_slab.borrow_mut().reserve_slot());
        chunk.init_slot(slot, text, style, options, density)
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
        pub(crate) fn borrow_node(&self) -> Ref<'_, TextModifierNode> {
            self.chunk.borrow_slot(self.slot)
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

#[cfg(target_arch = "wasm32")]
mod wasm_stub {
    use std::{
        cell::{Ref, RefCell},
        fmt,
        rc::Rc,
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
        pub(crate) fn upgrade_rc(&self) -> Option<Rc<Self>> {
            match self.0 {}
        }

        #[inline]
        pub(crate) fn borrow_slot_from_slab(_slab: &SlabNode) -> Option<Ref<'_, TextModifierNode>> {
            None
        }

        #[inline]
        pub(crate) fn slot_cell(&self, _slot: u8) -> &RefCell<dyn ModifierNode> {
            match self.0 {}
        }

        #[inline]
        pub(crate) fn inc_slot_ref(&self, _slot: u8) {
            match self.0 {}
        }

        #[inline]
        pub(crate) fn dec_slot_ref(&self, _slot: u8) {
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
        pub(crate) fn borrow_node(&self) -> Ref<'_, TextModifierNode> {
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
