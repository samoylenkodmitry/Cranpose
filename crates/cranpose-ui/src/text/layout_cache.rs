use std::rc::Rc;

use cranpose_core::collections::pass_aged::{KeyHash, PassAgedCache};
use cranpose_text::{CachedBody, TextLayoutBody};
use cranpose_ui_graphics::MemoryHeadroom;

use super::{
    TextAlign, measure::PreparedTextLayout, returning_texts::ReturningTexts, style::TextStyle,
    text_frame::TextFrame, text_key::TextKey,
};

// Prepared layouts kept across nodes. Each node keeps its own, so this serves
// the items a list composes again, a few screens of them.
const TEXT_PREPARED_CACHE_CAPACITY: usize = 1024;
// Layouts of draw scopes' text kept until a pass draws none of them, the
// last drawn taking the place of the one drawn longest ago.
const DRAWN_LAYOUTS: usize = 8;

// One layout offered to or evicted from `LayoutCache`: a compact single-pointer
// `TextLayoutBody` plus its wrap width for standard unconstrained-height
// layouts, or a full `Rc<PreparedTextLayout>` when custom overflow /
// `ScaleDown` / finite `max_height` applies.
#[derive(Clone)]
pub(super) enum CachedEntry {
    Compact { wrap: f32, body: TextLayoutBody },
    Prepared(Rc<PreparedTextLayout>),
}

impl CachedEntry {
    #[inline]
    pub(super) fn into_prepared_layout(self) -> super::layout_source::PreparedLayout {
        match self {
            Self::Compact { body, .. } => super::layout_source::PreparedLayout::Compact(body),
            Self::Prepared(prepared) => super::layout_source::PreparedLayout::Prepared(prepared),
        }
    }
}

// One layout entry retained inside `LayoutCache` with RAII cache-ref tracking.
#[derive(Clone)]
enum StoredEntry {
    Compact { wrap: f32, body: CachedBody },
    Prepared(Rc<PreparedTextLayout>),
}

const _: () = assert!(
    size_of::<StoredEntry>() <= 16,
    "StoredEntry stays at most 16 B"
);

impl StoredEntry {
    #[inline]
    fn from_entry(entry: &CachedEntry) -> Self {
        match entry {
            CachedEntry::Compact { wrap, body } => Self::Compact {
                wrap: *wrap,
                body: CachedBody::new(body.clone()),
            },
            CachedEntry::Prepared(prepared) => Self::Prepared(Rc::clone(prepared)),
        }
    }

    #[inline]
    fn into_entry(self) -> CachedEntry {
        match self {
            Self::Compact { wrap, body } => CachedEntry::Compact {
                wrap,
                body: body.into_body(),
            },
            Self::Prepared(prepared) => CachedEntry::Prepared(prepared),
        }
    }

    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn is_held_alone(&self) -> bool {
        match self {
            Self::Compact { body, .. } => !body.body().shares_lines(),
            Self::Prepared(prepared) => Rc::strong_count(prepared) == 1,
        }
    }

    fn matches(&self, frame: TextFrame) -> bool {
        match self {
            Self::Compact { wrap, body } => {
                frame.max_height.to_bits() == f32::INFINITY.to_bits()
                    && body
                        .body()
                        .holds_wrap(*wrap, (frame.min_width, frame.max_width))
            }
            Self::Prepared(prepared) => prepared.holds(frame),
        }
    }

    #[inline]
    fn as_found(&self) -> FoundEntry<'_> {
        match self {
            Self::Compact { body, .. } => FoundEntry::Compact(body.body()),
            Self::Prepared(prepared) => FoundEntry::Prepared(prepared),
        }
    }
}

enum FoundEntry<'a> {
    Compact(&'a TextLayoutBody),
    Prepared(&'a Rc<PreparedTextLayout>),
}

// Up to two cached layouts of one text at different widths, newest first.
// Single-width entries and common two-width entries (two held compact bodies or
// two prepared layouts) sit inline in 24 B with zero heap allocation, keeping
// `PassAgedCache` slots at the exact same size as `SmallVec<[Rc; 2]>`.
enum Widths {
    One(StoredEntry),
    TwoHeldCompact([CachedBody; 2]),
    TwoPrepared([Rc<PreparedTextLayout>; 2]),
    Two(Box<[StoredEntry; 2]>),
}

const _: () = assert!(size_of::<Widths>() <= 24, "Widths stays at most 24 B");

impl Widths {
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn find_ref(&self, frame: TextFrame) -> Option<FoundEntry<'_>> {
        match self {
            Self::One(StoredEntry::Compact { wrap, body }) => (frame.max_height.to_bits()
                == f32::INFINITY.to_bits()
                && body
                    .body()
                    .holds_wrap(*wrap, (frame.min_width, frame.max_width)))
            .then(|| FoundEntry::Compact(body.body())),
            _ => self.find_ref_slow(frame),
        }
    }

    #[cold]
    #[inline(never)]
    fn find_ref_slow(&self, frame: TextFrame) -> Option<FoundEntry<'_>> {
        match self {
            Self::One(entry) => entry.matches(frame).then(|| entry.as_found()),
            Self::TwoHeldCompact(pair) => {
                if frame.max_height.to_bits() != f32::INFINITY.to_bits() {
                    return None;
                }
                let target = (frame.min_width, frame.max_width);
                pair.iter()
                    .find(|body| body.body().holds_wrap(f32::NAN, target))
                    .map(|body| FoundEntry::Compact(body.body()))
            }
            Self::TwoPrepared(pair) => pair
                .iter()
                .find(|prepared| prepared.holds(frame))
                .map(FoundEntry::Prepared),
            Self::Two(pair) => pair
                .iter()
                .find(|entry| entry.matches(frame))
                .map(StoredEntry::as_found),
        }
    }

    // Puts `newest` first among the layouts of one text, keeping at most two.
    // Out of line, as only a text laid out at another width gets here.
    #[inline(never)]
    fn push_front(&mut self, newest: StoredEntry) {
        match self {
            Self::Two(pair) => {
                let prev = std::mem::replace(&mut pair[0], newest);
                pair[1] = prev;
            }
            Self::TwoHeldCompact(pair) => match newest {
                StoredEntry::Compact { body, .. } if body.body().has_hold() => {
                    let prev = std::mem::replace(&mut pair[0], body);
                    pair[1] = prev;
                }
                newest => {
                    let first = StoredEntry::Compact {
                        wrap: f32::NAN,
                        body: pair[0].clone(),
                    };
                    *self = Self::Two(Box::new([newest, first]));
                }
            },
            Self::TwoPrepared(pair) => match newest {
                StoredEntry::Prepared(newest) => {
                    let prev = std::mem::replace(&mut pair[0], newest);
                    pair[1] = prev;
                }
                newest => {
                    let first = StoredEntry::Prepared(Rc::clone(&pair[0]));
                    *self = Self::Two(Box::new([newest, first]));
                }
            },
            Self::One(prev) => {
                *self = match (&*prev, newest) {
                    (
                        StoredEntry::Compact { body: prev, .. },
                        StoredEntry::Compact { body: next, .. },
                    ) if prev.body().has_hold() && next.body().has_hold() => {
                        Self::TwoHeldCompact([next, prev.clone()])
                    }
                    (StoredEntry::Prepared(prev), StoredEntry::Prepared(newest)) => {
                        Self::TwoPrepared([newest, Rc::clone(prev)])
                    }
                    (prev, newest) => Self::Two(Box::new([newest, prev.clone()])),
                };
            }
        }
    }

    // The newest layout of a text the full cache let go, when the cache alone
    // held it on a heap with `headroom` to spare.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    fn take_held_alone(self, headroom: MemoryHeadroom) -> Option<CachedEntry> {
        if headroom != MemoryHeadroom::Ample {
            return None;
        }
        let first = match self {
            Self::One(entry) => entry,
            Self::TwoHeldCompact([first, _]) => StoredEntry::Compact {
                wrap: f32::NAN,
                body: first,
            },
            Self::TwoPrepared([first, _]) => StoredEntry::Prepared(first),
            Self::Two(pair) => {
                let [first, _] = *pair;
                first
            }
        };
        first.is_held_alone().then(|| first.into_entry())
    }
}

// What the cache holds of a text for a frame.
pub(super) enum Cached {
    // A compact body aligned to the frame, with zero `Rc<PreparedTextLayout>` allocation.
    Compact(TextLayoutBody),
    // A full prepared layout that breaks into the same lines, aligned to the frame.
    Held(Rc<PreparedTextLayout>),
    // No matching layout was held; `Some(miss)` indicates that `keep` should
    // store the newly built layout, while `None` skips the second cache borrow.
    Missed(Option<Miss>),
}

// How `keep` should store a layout built after a cache miss.
#[derive(Clone, Copy)]
pub(super) enum Miss {
    // Layouts at other widths, which a new one joins.
    OtherWidths(KeyHash),
    // Insert as the first layout for this key in `kept`.
    InsertAbsent(KeyHash),
    // Draw-scope text not yet seen again: keep only in `drawn`.
    DrawnUnreturned,
}

// How the cache keeps a layout it missed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CacheAdmission {
    // At once: a node's first text, which a list composes again.
    First,
    // Once it comes back: text a node changed in place, whose strings come
    // back only sometimes, as a stat's do, or never, as a ticker's. The
    // node keeps its own layout meanwhile.
    Changed,
    // Until a pass draws it no more, and for longer once it comes back: text
    // a draw scope draws, with no node to keep its layout.
    Drawn,
}

// The layouts recent passes used, shared across nodes.
pub(super) struct LayoutCache {
    kept: PassAgedCache<TextKey, Widths>,
    // A number drawn anew each frame keeps one or two layouts here, and a
    // string drawn every frame keeps its first.
    drawn: DrawnLayouts,
    // The texts changed in place or drawn lately: one laid out again while
    // here came back, and goes into `kept`.
    returning: ReturningTexts,
    // The host's memory headroom when the pass began. A tight heap keeps
    // no layout of a text that changes in place.
    headroom: MemoryHeadroom,
    // Room for the layouts a pass's start ages out, which `begin_pass`
    // lends and `give_back` returns empty.
    aged: Vec<CachedEntry>,
}

impl LayoutCache {
    pub(super) fn new() -> Self {
        Self {
            kept: PassAgedCache::with_capacity_at_least_one(TEXT_PREPARED_CACHE_CAPACITY),
            drawn: DrawnLayouts::default(),
            returning: ReturningTexts::new(TEXT_PREPARED_CACHE_CAPACITY),
            headroom: MemoryHeadroom::default(),
            aged: Vec::new(),
        }
    }

    // Drops every layout and every key it remembers.
    pub(super) fn clear(&mut self) {
        self.kept.clear();
        self.drawn = DrawnLayouts::default();
        self.returning.clear();
    }

    // Forgets the texts that changed in place or were drawn, and gives back
    // the room that took: the texts rest.
    pub(super) fn rest(&mut self) {
        self.returning.clear();
    }

    // What the cache holds of `key` for `frame`, laid out as `admission`
    // says: a layout that breaks into the same lines, aligned to its widths,
    // or layouts at other widths only, or nothing.
    pub(super) fn cached(
        &mut self,
        key: &TextKey,
        frame: TextFrame,
        (style, admission): (&TextStyle, CacheAdmission),
    ) -> Cached {
        let align = style.paragraph_style.text_align;
        if admission == CacheAdmission::Drawn
            && let Some(drawn) = self.cached_drawn(key, frame, align)
        {
            return Cached::Held(drawn);
        }
        let hash = self.kept.hash_key(key);
        let Some(widths) = self.kept.find_mut_hashed(hash, key) else {
            return Cached::Missed(self.plan_absent_miss(hash, key, admission));
        };
        match widths.find_ref(frame) {
            None => Cached::Missed(Some(Miss::OtherWidths(hash))),
            Some(FoundEntry::Compact(body)) => {
                if body.keeps_aligned_at_indent(align) {
                    return Cached::Compact(body.clone());
                }
                Self::align_compact_hit(widths, frame, align)
            }
            Some(FoundEntry::Prepared(_)) => Self::align_prepared_hit(widths, frame, align),
        }
    }

    #[cold]
    #[inline(never)]
    fn cached_drawn(
        &mut self,
        key: &TextKey,
        frame: TextFrame,
        align: TextAlign,
    ) -> Option<Rc<PreparedTextLayout>> {
        self.drawn.get(key, frame, align)
    }

    #[cold]
    #[inline(never)]
    fn align_compact_hit(widths: &mut Widths, frame: TextFrame, align: TextAlign) -> Cached {
        let target = (frame.min_width, frame.max_width);
        let (aligned, changed) = match widths.find_ref(frame) {
            Some(FoundEntry::Compact(body)) => {
                let aligned = body.aligned_at(target, align);
                let changed = !aligned.ptr_eq(body);
                (aligned, changed)
            }
            _ => unreachable!("align_compact_hit called for a matched compact entry"),
        };
        if changed {
            let wrap = aligned.wrap_width(target.0, target.1);
            widths.push_front(StoredEntry::Compact {
                wrap,
                body: CachedBody::new(aligned.clone()),
            });
        }
        Cached::Compact(aligned)
    }

    #[cold]
    #[inline(never)]
    fn align_prepared_hit(widths: &mut Widths, frame: TextFrame, align: TextAlign) -> Cached {
        let target = (frame.min_width, frame.max_width);
        let Some(FoundEntry::Prepared(held)) = widths.find_ref(frame) else {
            unreachable!("align_prepared_hit called for a matched prepared entry");
        };
        let aligned = held.at_widths(target, align, None);
        if !Rc::ptr_eq(&aligned, held) {
            widths.push_front(StoredEntry::Prepared(Rc::clone(&aligned)));
        }
        Cached::Held(aligned)
    }

    // Decides during the initial `cached` borrow whether an absent key will be
    // retained after layout, updating `returning` immediately so one-shot
    // misses skip the second `LayoutCache` borrow altogether.
    #[inline]
    fn plan_absent_miss(
        &mut self,
        hash: KeyHash,
        key: &TextKey,
        admission: CacheAdmission,
    ) -> Option<Miss> {
        match admission {
            CacheAdmission::First if self.kept.len() < self.kept.capacity() => {
                Some(Miss::InsertAbsent(hash))
            }
            _ if self.headroom == MemoryHeadroom::Tight => None,
            CacheAdmission::First | CacheAdmission::Changed => self
                .returning
                .seen_or_put(key.mixed_hash())
                .then_some(Miss::InsertAbsent(hash)),
            CacheAdmission::Drawn => {
                if self.returning.seen_or_put(key.mixed_hash()) {
                    Some(Miss::InsertAbsent(hash))
                } else {
                    Some(Miss::DrawnUnreturned)
                }
            }
        }
    }

    // Puts `entry`, laid out for `key` after `miss`, into the slot planned by
    // `cached`. Returns any layout a full cache let go for it when the cache
    // alone held that layout.
    pub(super) fn keep(
        &mut self,
        key: &TextKey,
        entry: &CachedEntry,
        miss: Miss,
    ) -> Option<CachedEntry> {
        match miss {
            Miss::OtherWidths(hash) => {
                if let Some(widths) = self.kept.find_mut_hashed(hash, key) {
                    widths.push_front(StoredEntry::from_entry(entry));
                }
                None
            }
            Miss::InsertAbsent(hash) => self.keep_first(hash, *key, entry),
            Miss::DrawnUnreturned => {
                if let CachedEntry::Prepared(prepared) = entry {
                    self.drawn.push(*key, Rc::clone(prepared));
                }
                None
            }
        }
    }

    // Keeps `entry` as the one layout of `key`; returns the layout a full
    // cache let go for it, as `keep` does. Out of line: a text drawn anew
    // each frame stops before it.
    #[inline(never)]
    fn keep_first(
        &mut self,
        hash: KeyHash,
        key: TextKey,
        entry: &CachedEntry,
    ) -> Option<CachedEntry> {
        let (_, widths) =
            self.kept
                .push_hashed(hash, key, Widths::One(StoredEntry::from_entry(entry)))?;
        widths.take_held_alone(self.headroom)
    }

    // Starts a layout pass on a host with `headroom`. It drops the drawn
    // layouts that the last pass did not draw, and the kept ones that no
    // pass asked for in the last `idle_passes`. Returns, in room that
    // `give_back` takes back, the layouts of those texts that the cache
    // alone held, which a tight heap drops too.
    pub(super) fn begin_pass(
        &mut self,
        idle_passes: u64,
        headroom: MemoryHeadroom,
    ) -> Vec<CachedEntry> {
        let aged = &mut self.aged;
        self.kept.begin_pass(idle_passes, |widths| {
            aged.extend(widths.take_held_alone(headroom));
        });
        self.drawn.begin_pass();
        self.returning.begin_pass(idle_passes);
        self.headroom = headroom;
        std::mem::take(&mut self.aged)
    }

    // Takes back the room `begin_pass` lent, empty, for the next pass.
    pub(super) fn give_back(&mut self, aged: Vec<CachedEntry>) {
        self.aged = aged;
    }
}

// The layouts of draw scopes' text the last pass drew, and the pass now.
#[derive(Default)]
struct DrawnLayouts {
    slots: Vec<DrawnLayout>,
    pass: u64,
}

struct DrawnLayout {
    key: TextKey,
    prepared: Rc<PreparedTextLayout>,
    // The pass that drew it last.
    pass: u64,
}

impl DrawnLayouts {
    // The layout of `key`, aligned to `frame`, marked drawn in this pass;
    // `None`, leaving no layout of `key`, when it breaks into other lines.
    fn get(
        &mut self,
        key: &TextKey,
        frame: TextFrame,
        align: TextAlign,
    ) -> Option<Rc<PreparedTextLayout>> {
        let index = self.slots.iter().position(|slot| slot.key == *key)?;
        let pass = self.pass;
        let slot = self.slots.get_mut(index)?;
        if !slot.prepared.holds(frame) {
            self.slots.swap_remove(index);
            return None;
        }
        slot.prepared = slot
            .prepared
            .at_widths((frame.min_width, frame.max_width), align, None);
        slot.pass = pass;
        Some(Rc::clone(&slot.prepared))
    }

    fn push(&mut self, key: TextKey, prepared: Rc<PreparedTextLayout>) {
        let drawn = DrawnLayout {
            key,
            prepared,
            pass: self.pass,
        };
        if self.slots.len() < DRAWN_LAYOUTS {
            self.slots.reserve_exact(DRAWN_LAYOUTS - self.slots.len());
            self.slots.push(drawn);
        } else if let Some(oldest) = self.slots.iter_mut().min_by_key(|slot| slot.pass) {
            *oldest = drawn;
        }
    }

    // Starts a pass: drops the layouts the last pass did not draw.
    fn begin_pass(&mut self) {
        self.pass += 1;
        let pass = self.pass;
        if self.slots.iter().any(|slot| pass - slot.pass > 1) {
            drop_undrawn(&mut self.slots, pass);
        }
    }
}

// Out of line on purpose: a pass whose texts drew what they drew before drops
// none, and inlined the drops take room in the code each pass runs.
#[inline(never)]
fn drop_undrawn(slots: &mut Vec<DrawnLayout>, pass: u64) {
    slots.retain(|slot| pass - slot.pass <= 1);
}
