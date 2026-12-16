// What a record draws, in final draw order: its draws and its children, as
// handles into the store, each record's in one span of the store's items.

use std::num::NonZeroU32;

use cranpose_core::{RecordId, collections::growth_slack::GrowthSlack};

/// One item of a record: a child record or one of the record's draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Item(NonZeroU32);

/// What an item is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemKind {
    /// A child record.
    Child,
    /// A draw primitive with its clip.
    Draw,
    /// A text.
    Text,
    /// A run of one draw command's primitives.
    Run,
    /// Shapes the store keeps in a chunk it shares among shape items.
    Shape,
}

const KIND_BITS: u32 = 3;
const KIND_MASK: u32 = (1 << KIND_BITS) - 1;

impl Item {
    pub(crate) fn new(kind: ItemKind, index: usize) -> Self {
        let tag = match kind {
            ItemKind::Child => 1,
            ItemKind::Draw => 2,
            ItemKind::Text => 3,
            ItemKind::Run => 4,
            ItemKind::Shape => 5,
        };
        let index = u32::try_from(index)
            .ok()
            .filter(|index| *index < 1 << (32 - KIND_BITS))
            .expect("a store holds fewer than 2^29 entries of a kind");
        Self(NonZeroU32::new(index << KIND_BITS | tag).expect("the kind tag is never zero"))
    }

    pub(crate) fn child(record: RecordId) -> Self {
        Self::new(ItemKind::Child, record.index())
    }

    /// What the item is.
    pub fn kind(self) -> ItemKind {
        match self.0.get() & KIND_MASK {
            1 => ItemKind::Child,
            2 => ItemKind::Draw,
            3 => ItemKind::Text,
            4 => ItemKind::Run,
            _ => ItemKind::Shape,
        }
    }

    pub(crate) fn index(self) -> usize {
        (self.0.get() >> KIND_BITS) as usize
    }

    /// The child record, when the item is one.
    pub fn as_child(self) -> Option<RecordId> {
        (self.kind() == ItemKind::Child)
            .then(|| RecordId::from_index(self.index()).expect("a child item names a record row"))
    }
}

// A record's entries in a pool: `len` of them from `start`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Span {
    start: u32,
    len: u32,
}

impl Span {
    pub(crate) fn len(self) -> usize {
        self.len as usize
    }

    fn range(self) -> std::ops::Range<usize> {
        self.start as usize..(self.start + self.len) as usize
    }
}

// Non-generic free-list allocator shared by every `SpanPool<T>` so each item
// type does not duplicate size-class and free-list bookkeeping.
#[derive(Clone, Copy)]
enum SpanAlloc {
    Empty,
    Copy(Span),
    Append { target: Span, cap: usize },
}

#[derive(Clone, Default)]
struct SpanFreeList {
    free: Vec<Vec<u32>>,
}

impl SpanFreeList {
    fn free_span(&mut self, span: Span) {
        if span.len == 0 {
            return;
        }
        let class = class_of(span.len);
        if self.free.len() <= class {
            self.free.resize_with(class + 1, Vec::new);
        }
        self.free[class].push(span.start);
    }

    #[inline(never)]
    fn prepare(&mut self, span: Span, new_len: usize, pool_len: usize) -> SpanAlloc {
        if new_len == 0 {
            self.free_span(span);
            return SpanAlloc::Empty;
        }
        let len = u32::try_from(new_len).expect("a record holds fewer than 2^32 entries");
        if span.len > 0 && class_of(span.len) == class_of(len) {
            return SpanAlloc::Copy(Span {
                start: span.start,
                len,
            });
        }
        self.free_span(span);
        let class = class_of(len);
        if let Some(start) = self.free.get_mut(class).and_then(Vec::pop) {
            return SpanAlloc::Copy(Span { start, len });
        }
        let start = u32::try_from(pool_len).expect("fewer than 2^32 items");
        SpanAlloc::Append {
            target: Span { start, len },
            cap: 1usize << class,
        }
    }

    fn free_slots(&self) -> usize {
        self.free
            .iter()
            .enumerate()
            .map(|(class, starts)| starts.len() << class)
            .sum()
    }

    fn heap_bytes(&self) -> usize {
        self.free.capacity() * size_of::<Vec<u32>>()
            + self
                .free
                .iter()
                .map(|class| class.capacity() * size_of::<u32>())
                .sum::<usize>()
    }

    fn clear(&mut self) {
        self.free.clear();
    }
}

// Entries of the store's records, each record's in one span. A span takes
// room of the power of two at or above its length, so it grows in place up
// to that room; a freed span's room goes to the next span of its size class.
#[derive(Clone)]
pub(crate) struct SpanPool<T> {
    items: Vec<T>,
    free: SpanFreeList,
}

impl<T> Default for SpanPool<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            free: SpanFreeList::default(),
        }
    }
}

fn class_of(len: u32) -> usize {
    len.next_power_of_two().trailing_zeros() as usize
}

impl<T: Copy> SpanPool<T> {
    pub(crate) fn span(&self, span: Span) -> &[T] {
        &self.items[span.range()]
    }

    pub(crate) fn span_mut(&mut self, span: Span) -> &mut [T] {
        &mut self.items[span.range()]
    }

    #[inline]
    pub(crate) fn write_into(dst: &mut [T], items: &[T]) {
        match items {
            [] => {}
            [only] => dst[0] = *only,
            [first, second] => {
                dst[0] = *first;
                dst[1] = *second;
            }
            _ => dst.copy_from_slice(items),
        }
    }

    // Writes `items` into `span`'s room when they fit it, else into new
    // room, giving the old back.
    pub(crate) fn write(&mut self, span: Span, items: &[T]) -> Span {
        // Most often a record keeps as many entries as it held.
        if items.len() == span.len() {
            Self::write_into(&mut self.items[span.range()], items);
            return span;
        }
        match self.free.prepare(span, items.len(), self.items.len()) {
            SpanAlloc::Empty => Span::default(),
            SpanAlloc::Copy(target) => {
                Self::write_into(&mut self.items[target.range()], items);
                target
            }
            SpanAlloc::Append { target, cap } => {
                match items {
                    [only] => self.items.push(*only),
                    [first, second] => {
                        self.items.reserve(2);
                        self.items.push(*first);
                        self.items.push(*second);
                    }
                    _ => {
                        self.items.extend_from_slice(items);
                        self.items.resize(target.start as usize + cap, items[0]);
                    }
                }
                target
            }
        }
    }

    pub(crate) fn free_span(&mut self, span: Span) {
        self.free.free_span(span);
    }

    pub(crate) fn heap_bytes(&self) -> usize {
        self.items.capacity() * size_of::<T>() + self.free.heap_bytes()
    }

    // Lets go of every span, and of the room of the free lists, which no
    // removal takes again.
    pub(crate) fn clear(&mut self) {
        self.items.clear();
        self.free.clear();
    }

    pub(crate) fn trim_growth_slack(&mut self) {
        self.items.trim_growth_slack();
    }

    // Once free spans hold more than half of the room, moves the spans
    // `spans` names into room of their own, in order, each in the room of
    // its size class, so the room of the free spans goes. `spans` names
    // every span the pool holds.
    pub(super) fn pack<'a>(&mut self, spans: impl Iterator<Item = &'a mut Span>) {
        let free = self.free.free_slots();
        if 2 * free <= self.items.len() {
            return;
        }
        let mut packed = Self {
            items: Vec::with_capacity(self.items.len() - free),
            free: SpanFreeList::default(),
        };
        for span in spans {
            *span = packed.write(Span::default(), self.span(*span));
        }
        *self = packed;
    }
}

// Lists of items a writer fills before it writes them to their record, kept
// between updates so a writer allocates no list of its own.
#[derive(Clone, Default)]
pub(crate) struct ItemLists {
    lists: Vec<Vec<Item>>,
    leaves: Vec<Vec<super::OwnedLeaf>>,
    children: Vec<Vec<cranpose_core::NodeId>>,
}

impl ItemLists {
    pub(crate) fn take(&mut self) -> Vec<Item> {
        self.lists.pop().unwrap_or_default()
    }

    pub(crate) fn take_leaves(&mut self) -> Vec<super::OwnedLeaf> {
        self.leaves.pop().unwrap_or_default()
    }

    pub(crate) fn take_children(&mut self) -> Vec<cranpose_core::NodeId> {
        self.children.pop().unwrap_or_default()
    }

    // Gives back the room of the kept scratch lists past what the largest
    // record needs.
    pub(super) fn shrink_to(&mut self, max_items: usize, max_leaves: usize) {
        for list in &mut self.lists {
            list.shrink_to(max_items);
        }
        for list in &mut self.leaves {
            list.shrink_to(max_leaves);
        }
        for list in &mut self.children {
            list.shrink_to(max_items);
        }
    }

    pub(crate) fn give(&mut self, mut list: Vec<Item>) {
        list.clear();
        if list.capacity() > 0 {
            self.lists.push(list);
        }
    }

    pub(crate) fn give_leaves(&mut self, mut list: Vec<super::OwnedLeaf>) {
        list.clear();
        if list.capacity() > 0 {
            self.leaves.push(list);
        }
    }

    pub(crate) fn give_children(&mut self, mut list: Vec<cranpose_core::NodeId>) {
        list.clear();
        if list.capacity() > 0 {
            self.children.push(list);
        }
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.lists.capacity() * size_of::<Vec<Item>>()
            + self
                .lists
                .iter()
                .map(|list| list.capacity() * size_of::<Item>())
                .sum::<usize>()
            + self.leaves.capacity() * size_of::<Vec<super::OwnedLeaf>>()
            + self
                .leaves
                .iter()
                .map(|list| list.capacity() * size_of::<super::OwnedLeaf>())
                .sum::<usize>()
            + self.children.capacity() * size_of::<Vec<cranpose_core::NodeId>>()
            + self
                .children
                .iter()
                .map(|list| list.capacity() * size_of::<cranpose_core::NodeId>())
                .sum::<usize>()
    }
}
