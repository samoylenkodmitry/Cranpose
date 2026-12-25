use std::rc::Rc;

use cranpose_core::collections::pass_aged::PassAgedCache;
use cranpose_text::TextLayoutBody;
use cranpose_ui_graphics::MemoryHeadroom;
use smallvec::{SmallVec, smallvec};

use super::{
    TextAlign, measure::PreparedTextLayout, returning_texts::ReturningTexts, style::TextStyle,
    text_frame::TextFrame, text_key::TextKey,
};

/// Prepared layouts kept across nodes. Each node keeps its own, so this
/// serves the items a list composes again, a few screens of them.
const TEXT_PREPARED_CACHE_CAPACITY: usize = 1024;
// Layouts kept for one text at different widths.
const WIDTHS_PER_TEXT: usize = 2;
// Layouts of draw scopes' text kept until a pass draws none of them, the
// last drawn taking the place of the one drawn longest ago.
const DRAWN_LAYOUTS: usize = 8;

// One cached layout entry: a compact single-pointer `TextLayoutBody` for
// standard unconstrained-height layouts, or a full `Rc<PreparedTextLayout>`
// when custom overflow / `ScaleDown` / finite `max_height` applies.
#[derive(Clone)]
pub(super) enum CachedEntry {
    Compact {
        min_width: f32,
        max_width: f32,
        body: TextLayoutBody,
    },
    Prepared(Rc<PreparedTextLayout>),
}

impl CachedEntry {
    fn is_held_alone(&self) -> bool {
        match self {
            Self::Compact { body, .. } => !body.shares_lines(),
            Self::Prepared(prepared) => Rc::strong_count(prepared) == 1,
        }
    }
}

// The layouts of one text at different widths, the newest first.
type Widths = SmallVec<[CachedEntry; WIDTHS_PER_TEXT]>;

// What the cache holds of a text for a frame.
pub(super) enum Cached {
    // A compact body aligned to the frame, with zero `Rc<PreparedTextLayout>` allocation.
    Compact(TextLayoutBody),
    // A full prepared layout that breaks into the same lines, aligned to the frame.
    Held(Rc<PreparedTextLayout>),
    Missed(Miss),
}

// What the cache holds of a text it holds no layout of for a frame.
#[derive(Clone, Copy)]
pub(super) enum Miss {
    // Layouts at other widths, which a new one joins.
    OtherWidths,
    Absent,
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
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn cached(
        &mut self,
        key: TextKey,
        frame: TextFrame,
        (style, admission): (&TextStyle, CacheAdmission),
    ) -> Cached {
        let align = style.paragraph_style.text_align;
        if admission == CacheAdmission::Drawn
            && let Some(drawn) = self.drawn.get(key, frame, align)
        {
            return Cached::Held(drawn);
        }
        let Some(widths) = self.kept.get_mut(&key) else {
            return Cached::Missed(Miss::Absent);
        };
        let target = (frame.min_width, frame.max_width);
        let unbounded_height = frame.max_height.to_bits() == f32::INFINITY.to_bits();
        let found = widths.iter().find_map(|entry| match entry {
            CachedEntry::Compact {
                min_width,
                max_width,
                body,
            } if unbounded_height && body.holds((*min_width, *max_width), target) => {
                Some(CachedEntry::Compact {
                    min_width: *min_width,
                    max_width: *max_width,
                    body: body.clone(),
                })
            }
            CachedEntry::Prepared(prepared) if prepared.holds(frame) => {
                Some(CachedEntry::Prepared(Rc::clone(prepared)))
            }
            _ => None,
        });
        match found {
            None => Cached::Missed(Miss::OtherWidths),
            Some(CachedEntry::Compact { body, .. }) => {
                let aligned = body.aligned_at(target, align, None);
                if !aligned.ptr_eq(&body) {
                    remember(
                        widths,
                        &CachedEntry::Compact {
                            min_width: target.0,
                            max_width: target.1,
                            body: aligned.clone(),
                        },
                    );
                }
                Cached::Compact(aligned)
            }
            Some(CachedEntry::Prepared(held)) => {
                let aligned = held.at_widths(target, align, None);
                if !Rc::ptr_eq(&aligned, &held) {
                    remember(widths, &CachedEntry::Prepared(Rc::clone(&aligned)));
                }
                Cached::Held(aligned)
            }
        }
    }

    // Puts `entry`, laid out for `key` after `miss`, beside the layouts
    // of `key` at other widths, or keeps it as `admission` says when the
    // cache held none. Returns the layout of the text that a full cache let
    // go for it, when the cache alone held that layout.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn keep(
        &mut self,
        key: TextKey,
        entry: &CachedEntry,
        (miss, admission): (Miss, CacheAdmission),
    ) -> Option<CachedEntry> {
        if let Miss::OtherWidths = miss {
            if let Some(widths) = self.kept.get_mut(&key) {
                remember(widths, entry);
            }
            return None;
        }
        match admission {
            CacheAdmission::First => {}
            _ if self.headroom == MemoryHeadroom::Tight => return None,
            CacheAdmission::Changed | CacheAdmission::Drawn => {
                let hash = key.mixed_hash();
                if !self.returning.contains(hash) {
                    self.returning.put(hash);
                    if admission == CacheAdmission::Drawn
                        && let CachedEntry::Prepared(prepared) = entry
                    {
                        self.drawn.push(key, Rc::clone(prepared));
                    }
                    return None;
                }
            }
        }
        self.keep_first(key, entry)
    }

    // Keeps `entry` as the one layout of `key`; returns the layout a full
    // cache let go for it, as `keep` does. Out of line: a text drawn anew
    // each frame stops before it.
    #[inline(never)]
    fn keep_first(&mut self, key: TextKey, entry: &CachedEntry) -> Option<CachedEntry> {
        let (_, mut widths) = self.kept.push(key, smallvec![entry.clone()])?;
        held_alone(&mut widths, self.headroom)
    }

    // Starts a layout pass on a host with `headroom`. It drops the drawn
    // layouts that the last pass did not draw, and the kept ones that no
    // pass asked for in the last `idle_passes`. Returns, in room that
    // `give_back` takes back, the layouts of those texts that the cache
    // alone held, which a tight heap drops too.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn begin_pass(
        &mut self,
        idle_passes: u64,
        headroom: MemoryHeadroom,
    ) -> Vec<CachedEntry> {
        let aged = &mut self.aged;
        self.kept.begin_pass(idle_passes, |mut widths| {
            aged.extend(held_alone(&mut widths, headroom));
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

// The first layout of `widths`, the layouts of a text the full cache let
// go, when the cache alone held it on a heap with `headroom` to spare.
fn held_alone(widths: &mut Widths, headroom: MemoryHeadroom) -> Option<CachedEntry> {
    let alone = widths.first().is_some_and(CachedEntry::is_held_alone);
    (alone && headroom == MemoryHeadroom::Ample).then(|| widths.swap_remove(0))
}

// Puts `entry` first among the layouts of one text, keeping the newest.
// Out of line, as only a text laid out at another width gets here.
#[inline(never)]
fn remember(widths: &mut Widths, entry: &CachedEntry) {
    widths.truncate(WIDTHS_PER_TEXT - 1);
    widths.insert(0, entry.clone());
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
        key: TextKey,
        frame: TextFrame,
        align: TextAlign,
    ) -> Option<Rc<PreparedTextLayout>> {
        let index = self.slots.iter().position(|slot| slot.key == key)?;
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

// forwards on purpose: a pass whose texts drew what they drew before drops
// none, and inlined the drops take room in the code each pass runs.
#[inline(never)]
fn drop_undrawn(slots: &mut Vec<DrawnLayout>, pass: u64) {
    slots.retain(|slot| pass - slot.pass <= 1);
}
