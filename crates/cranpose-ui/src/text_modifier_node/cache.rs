use std::{rc::Rc, sync::Arc};

use cranpose_text::{RenderString, TextAlign, TextLayout, TextLayoutBody};
use cranpose_ui_layout::{AlignmentLines, BoundRange};
use smallvec::{SmallVec, smallvec};

use super::RareTextOptions;
use crate::{
    modifier::Size,
    text::{AnnotatedString, PreparedTextLayout},
};

const BODY_FLAG_FIXED_WIDTH: u8 = 1 << 0;
pub(super) const BODY_FLAG_MEASURED: u8 = 1 << 1;
const BODY_FLAG_EXACT_CONTENT: u8 = 1 << 2;
const BODY_FLAG_EXACT_MAX: u8 = 1 << 3;
const BODY_EXACT_MASK: u8 = BODY_FLAG_EXACT_CONTENT | BODY_FLAG_EXACT_MAX;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HoldLookup {
    Skip,
    Find,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StoreMode {
    Unmeasured,
    Measured(HoldLookup),
}

#[derive(Clone, Copy)]
pub(super) struct CachedTextMeasure {
    pub(super) size: Size,
    pub(super) alignment_lines: AlignmentLines,
    pub(super) kept: Option<(Size, BoundRange)>,
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn kept_if_requested(
    body: &TextLayoutBody,
    flags: u8,
    max_width: f32,
    bounds: TextBounds,
    lookup: HoldLookup,
) -> Option<(Size, BoundRange)> {
    (lookup == HoldLookup::Find)
        .then(|| compact_kept_size_and_widths(body, flags, max_width, bounds))
        .flatten()
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn measure_one_body_cached(
    (flags, max_width, body): (&mut u8, &mut f32, &mut TextLayoutBody),
    bounds: TextBounds,
    align: TextAlign,
    lookup: HoldLookup,
) -> Option<CachedTextMeasure> {
    let current = compact_widths(*flags, *max_width);
    let (size, kept) = if current.0.to_bits() == bounds.widths.0.to_bits()
        && current.1.to_bits() == bounds.widths.1.to_bits()
    {
        *flags |= BODY_FLAG_MEASURED;
        (
            compact_size_fast(body, *flags, *max_width),
            kept_if_requested(body, *flags, *max_width, bounds, lookup),
        )
    } else if let Some(fixed) = inline_kind(bounds.widths)
        && let Some(width) = body.try_realign(current, bounds.widths, align)
    {
        *max_width = bounds.widths.1;
        let fixed_bit = if fixed { BODY_FLAG_FIXED_WIDTH } else { 0 };
        let shape = if fixed && body.is_single_exact_max(bounds.widths.1) {
            BODY_FLAG_EXACT_MAX
        } else if !fixed && body.is_single_exact_content(bounds.widths.1) {
            BODY_FLAG_EXACT_CONTENT
        } else {
            0
        };
        *flags = (*flags & !(BODY_FLAG_FIXED_WIDTH | BODY_EXACT_MASK))
            | fixed_bit
            | shape
            | BODY_FLAG_MEASURED;
        (
            Size::new(width, body.height()),
            kept_if_requested(body, *flags, *max_width, bounds, lookup),
        )
    } else {
        let (size, max_widths) = compact_kept_size_and_widths(body, *flags, *max_width, bounds)?;
        *flags |= BODY_FLAG_MEASURED;
        (
            size,
            (lookup == HoldLookup::Find).then_some((size, max_widths)),
        )
    };
    Some(CachedTextMeasure {
        size,
        alignment_lines: compact_alignment_lines(body),
        kept,
    })
}

// A cached layout entry borrowed from `TextLayoutCache` without forcing an
// `Rc<PreparedTextLayout>` allocation.
pub(super) enum MeasuredEntry<'a> {
    Compact {
        flags: u8,
        max_width: f32,
        body: &'a TextLayoutBody,
    },
    Prepared(&'a Rc<PreparedTextLayout>),
}

// Validated inline `OneBody` slot metadata returned by `inline_slot`.
#[derive(Clone, Copy)]
pub(super) struct InlineSlot {
    flags: u8,
    stamp: u16,
}

// Live inline `OneBody` unpacked for cold promotion into `Many`.
pub(super) struct InlineBody {
    pub(super) widths: (f32, f32),
    pub(super) stamp: LayoutStamp,
    measured: Measured,
    pub(super) body: TextLayoutBody,
}

#[inline]
pub(super) fn compact_to_layout(body: &TextLayoutBody, flags: u8, max_width: f32) -> TextLayout {
    if (flags & BODY_FLAG_EXACT_CONTENT) != 0 {
        body.to_exact_layout(body.content_width())
    } else if (flags & BODY_FLAG_EXACT_MAX) != 0 {
        body.to_exact_layout(max_width)
    } else {
        body.to_layout(compact_widths(flags, max_width))
    }
}

#[inline]
fn compact_alignment_lines(body: &TextLayoutBody) -> AlignmentLines {
    let (first, last) = body.baselines();
    AlignmentLines::new(Some(first), Some(last))
}

#[inline]
fn compact_size(body: &TextLayoutBody, (min_width, max_width): (f32, f32)) -> Size {
    Size::new(
        body.width_between(min_width, max_width).min(max_width),
        body.height(),
    )
}

#[inline]
fn compact_size_fast(body: &TextLayoutBody, flags: u8, max_width: f32) -> Size {
    if (flags & BODY_FLAG_EXACT_CONTENT) != 0 {
        Size::new(body.content_width(), body.height())
    } else if (flags & BODY_FLAG_EXACT_MAX) != 0 {
        Size::new(max_width, body.height())
    } else {
        compact_size(body, compact_widths(flags, max_width))
    }
}

#[cfg_attr(not(target_arch = "wasm32"), inline)]
fn compact_kept_size_and_widths(
    body: &TextLayoutBody,
    flags: u8,
    max_width: f32,
    bounds: TextBounds,
) -> Option<(Size, BoundRange)> {
    if bounds.max_height.to_bits() != f32::INFINITY.to_bits() {
        return None;
    }
    if (flags & BODY_FLAG_EXACT_CONTENT) != 0 {
        if bounds.widths.0.to_bits() != 0 {
            return None;
        }
        let width = body.content_width();
        return (bounds.widths.1 >= width)
            .then_some((Size::new(width, body.height()), BoundRange::from(width)));
    }
    if (flags & BODY_FLAG_EXACT_MAX) != 0 {
        return (bounds.widths.0.to_bits() == max_width.to_bits() && bounds.widths.1 >= max_width)
            .then_some((
                Size::new(max_width, body.height()),
                BoundRange::from(max_width),
            ));
    }
    let (min_width, max_width) = compact_widths(flags, max_width);
    if bounds.widths.0.to_bits() != min_width.to_bits() {
        return None;
    }
    let (width, (low, high)) = body.kept_width_range((min_width, max_width));
    let max_widths = if max_width < width {
        BoundRange::exactly(max_width)
    } else {
        BoundRange {
            low: low.max(width),
            high,
        }
    };
    max_widths
        .contains(bounds.widths.1)
        .then_some((Size::new(width.min(max_width), body.height()), max_widths))
}

#[inline]
pub(super) fn compact_widths(flags: u8, max_width: f32) -> (f32, f32) {
    let min_width = if (flags & BODY_FLAG_FIXED_WIDTH) != 0 {
        max_width
    } else {
        0.0
    };
    (min_width, max_width)
}

// The fonts and the display scale a layout was laid out with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LayoutStamp(u32);

impl LayoutStamp {
    // Those in force now.
    #[inline]
    pub(super) fn now() -> Self {
        Self(crate::render_state::text_layout_stamp())
    }

    #[inline]
    pub(super) fn of_context(context: &crate::render_state::AppContext) -> Self {
        Self(context.text_layout_stamp())
    }

    #[inline]
    pub(super) fn matches_short(self, stamp: u16) -> bool {
        u32::from(stamp) == self.0
    }
}

const KEPT_LAYOUTS: usize = 4;

// The widths a text lays out between, and the height a text that scales
// down fits in: no limit for any other text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TextBounds {
    pub(super) widths: (f32, f32),
    pub(super) max_height: f32,
}

impl TextBounds {
    // Between `widths`, with no height limit, as an intrinsic size asks.
    pub(super) fn between(widths: (f32, f32)) -> Self {
        Self {
            widths,
            max_height: f32::INFINITY,
        }
    }

    // What `layout` was laid out in, from `min_width`.
    fn of(layout: &PreparedTextLayout, min_width: f32) -> Self {
        Self {
            widths: (min_width, layout.max_width()),
            max_height: layout.fitted_height(),
        }
    }

    // Whether `layout` breaks into the same lines in these bounds.
    fn held_by(self, layout: &PreparedTextLayout) -> bool {
        layout.fitted_in(self.max_height) && layout.layout.holds(self.widths.0, self.widths.1)
    }
}

// The max widths at which `layout`, laid out from `min_width`, stands for its
// text as it is, its lines and size the same, when `bounds` are among them.
#[inline]
fn kept_widths(
    layout: &PreparedTextLayout,
    min_width: f32,
    bounds: TextBounds,
) -> Option<BoundRange> {
    if bounds.widths.0.to_bits() != min_width.to_bits() || !layout.fitted_in(bounds.max_height) {
        return None;
    }
    let max_widths = layout.max_widths_kept(min_width);
    max_widths.contains(bounds.widths.1).then_some(max_widths)
}

// One of the layouts of a text that keeps several.
#[derive(Debug)]
pub(super) struct KeptLayout {
    min_width: f32,
    stamp: LayoutStamp,
    layout: Rc<PreparedTextLayout>,
}

impl KeptLayout {
    // `kept_widths` while the layout stands for the fonts and scale of `now`.
    fn kept_widths(&self, bounds: TextBounds, now: LayoutStamp) -> Option<BoundRange> {
        if self.stamp != now {
            return None;
        }
        kept_widths(&self.layout, self.min_width, bounds)
    }
}

// What a node that keeps several layouts measured last.
#[derive(Debug)]
enum Measured {
    Nothing,
    // A text that it shows no more, between `widths`.
    Replaced { widths: (f32, f32) },
    // The layout at this place, whose size it takes.
    Kept(u8),
}

impl Measured {
    fn of_flags(flags: u8) -> Self {
        if (flags & BODY_FLAG_MEASURED) != 0 {
            Self::Kept(0)
        } else {
            Self::Nothing
        }
    }
}

// The layouts of a text that keeps several. They stay with the node: a text
// that took two layouts takes two again when it changes.
#[derive(Debug)]
pub(super) struct KeptLayouts {
    // The newest first. No text keeps more than these, so they stay in place.
    layouts: SmallVec<[KeptLayout; KEPT_LAYOUTS]>,
    measured: Measured,
}

impl KeptLayouts {
    fn measured(&self) -> Option<&KeptLayout> {
        match self.measured {
            Measured::Kept(at) => self.layouts.get(usize::from(at)),
            _ => None,
        }
    }

    // What the node measured its text in last; `None` when it never did.
    fn measured_bounds(&self) -> Option<TextBounds> {
        match self.measured {
            Measured::Replaced { widths } => Some(TextBounds::between(widths)),
            _ => self
                .measured()
                .map(|kept| TextBounds::of(&kept.layout, kept.min_width)),
        }
    }

    // Takes the newest layout as the one whose size the node takes.
    fn measure_newest(&mut self) -> &Rc<PreparedTextLayout> {
        self.measured = Measured::Kept(0);
        &self.layouts[0].layout
    }

    // Holds `newest` first, beside the others.
    fn push(&mut self, newest: KeptLayout) {
        self.layouts.insert(0, newest);
        if let Measured::Kept(at) = &mut self.measured {
            *at += 1;
        }
    }

    // Lets the layouts go with the text they lay out, and keeps the widths the
    // node measured it between.
    fn retire(
        &mut self,
        replaced: Option<Arc<RenderString>>,
        context: Option<&crate::render_state::AppContext>,
    ) {
        if let Some(bounds) = self.measured_bounds() {
            self.measured = Measured::Replaced {
                widths: bounds.widths,
            };
        }
        let mut kept_string = false;
        for kept in self.layouts.drain(..) {
            if let Some(context) = context {
                kept_string |= context.text.retire_prepared(replaced.as_ref(), kept.layout);
            }
        }
        if !kept_string
            && let Some(replaced) = replaced
            && let Some(context) = context
        {
            context.text.retire_render(replaced);
        }
    }

    // The oldest of the layouts whose size the node does not take, let go
    // when as many are held as may be.
    fn pop_if_full(&mut self) -> Option<Rc<PreparedTextLayout>> {
        if self.layouts.len() < KEPT_LAYOUTS {
            return None;
        }
        let last = self.layouts.len() - 1;
        let oldest = match &mut self.measured {
            Measured::Kept(at) if usize::from(*at) == last => {
                *at -= 1;
                last - 1
            }
            _ => last,
        };
        Some(self.layouts.remove(oldest).layout)
    }

    fn find_kept(&self, bounds: TextBounds, now: LayoutStamp) -> Option<(Size, BoundRange)> {
        self.layouts
            .iter()
            .find_map(|kept| Some((kept.layout.size(), kept.kept_widths(bounds, now)?)))
    }

    // `TextLayoutCache::measure_in` among these layouts, of which it brings
    // the one it takes first. Out of line: most nodes hold one.
    #[inline(never)]
    fn measure_in(
        &mut self,
        bounds: TextBounds,
        now: LayoutStamp,
    ) -> Option<&Rc<PreparedTextLayout>> {
        let latest = self.layouts.first_mut()?;
        if latest.stamp == now && realign(&mut latest.layout, bounds) {
            latest.min_width = bounds.widths.0;
        } else {
            let index = self
                .layouts
                .iter()
                .position(|kept| kept.kept_widths(bounds, now).is_some())?;
            self.layouts[..=index].rotate_right(1);
        }
        Some(self.measure_newest())
    }
}

#[derive(Debug)]
pub(super) struct RareTextCache {
    pub(super) rare: RareTextOptions,
    pub(super) cache: TextLayoutCache,
}

// The layouts of a text node, 16 B, so the node takes 48. Most nodes keep the
// one layout they measured, from no min width or at a fixed width, inline.
#[derive(Debug, Default)]
pub(super) enum TextLayoutCache {
    #[default]
    Empty,
    // None: the text changed since the node measured it between `widths`.
    Unlaid {
        widths: (f32, f32),
    },
    OneBody {
        flags: u8,
        stamp: u16,
        max_width: f32,
        body: TextLayoutBody,
    },
    Many(Box<KeptLayouts>),
    // The options that few texts set, beside the layouts.
    WithRare(Box<RareTextCache>),
}

const _: () = assert!(
    size_of::<TextLayoutCache>() <= 16,
    "TextLayoutCache stays at most 16 B"
);

// Whether a layout between `widths` is at a fixed width, for one that a cache
// can hold inline: at a fixed width or from no min width.
#[inline]
fn inline_kind((min_width, max_width): (f32, f32)) -> Option<bool> {
    let bare = min_width.to_bits() == 0;
    (bare || min_width.to_bits() == max_width.to_bits()).then_some(!bare)
}

impl TextLayoutCache {
    pub(super) fn from_rare(rare: Option<Box<RareTextOptions>>) -> Self {
        match rare {
            Some(rare) => Self::WithRare(Box::new(RareTextCache {
                rare: *rare,
                cache: Self::Empty,
            })),
            None => Self::Empty,
        }
    }

    #[inline]
    fn cache_part(&self) -> &Self {
        match self {
            Self::WithRare(boxed) => &boxed.cache,
            other => other,
        }
    }

    #[inline]
    fn cache_part_mut(&mut self) -> &mut Self {
        match self {
            Self::WithRare(boxed) => &mut boxed.cache,
            other => other,
        }
    }

    #[inline]
    pub(super) fn rare(&self) -> Option<&RareTextOptions> {
        match self {
            Self::WithRare(boxed) => Some(&boxed.rare),
            _ => None,
        }
    }

    // The text with the handlers of its links, for a text that has some.
    #[inline]
    pub(super) fn handled_text(&self) -> Option<&AnnotatedString> {
        self.rare()?.annotated_with_handlers.as_ref()
    }

    #[inline]
    pub(super) fn rare_mut(&mut self) -> Option<&mut RareTextOptions> {
        match self {
            Self::WithRare(boxed) => Some(&mut boxed.rare),
            _ => None,
        }
    }

    pub(super) fn replace_rare(&mut self, rare: Option<Box<RareTextOptions>>) {
        match (self, rare) {
            (Self::WithRare(boxed), Some(next)) => boxed.rare = *next,
            (slot, Some(next)) => {
                let inner = std::mem::take(slot);
                *slot = Self::WithRare(Box::new(RareTextCache {
                    rare: *next,
                    cache: inner,
                }));
            }
            (slot @ Self::WithRare(_), None) => {
                if let Self::WithRare(boxed) = std::mem::take(slot) {
                    *slot = boxed.cache;
                }
            }
            (_, None) => {}
        }
    }

    // Returns the inline `OneBody` slot metadata when this cache can hold a new
    // compact body inline.
    #[inline]
    pub(super) fn inline_slot(&self, bounds: TextBounds, now: LayoutStamp) -> Option<InlineSlot> {
        if bounds.max_height.to_bits() != f32::INFINITY.to_bits() {
            return None;
        }
        let fixed_width = inline_kind(bounds.widths)?;
        let stamp = u16::try_from(now.0).ok()?;
        let can_replace = match self.cache_part() {
            Self::Empty | Self::Unlaid { .. } => true,
            Self::OneBody { stamp, .. } => !now.matches_short(*stamp),
            Self::Many(_) | Self::WithRare(_) => false,
        };
        can_replace.then_some(InlineSlot {
            flags: if fixed_width {
                BODY_FLAG_FIXED_WIDTH
            } else {
                0
            },
            stamp,
        })
    }

    // The layout whose size the node takes, while it stands for the fonts
    // and the scale of `now`.
    #[inline]
    pub(super) fn measured_entry(&self, now: LayoutStamp) -> Option<MeasuredEntry<'_>> {
        match self.cache_part() {
            Self::OneBody {
                flags,
                stamp,
                max_width,
                body,
            } if (*flags & BODY_FLAG_MEASURED) != 0 && now.matches_short(*stamp) => {
                Some(MeasuredEntry::Compact {
                    flags: *flags,
                    max_width: *max_width,
                    body,
                })
            }
            Self::Many(kept) => kept
                .measured()
                .filter(|kept| kept.stamp == now)
                .map(|kept| MeasuredEntry::Prepared(&kept.layout)),
            _ => None,
        }
    }

    // What the node measured its text in last; `None` when it never did.
    pub(super) fn measured_bounds(&self) -> Option<TextBounds> {
        match self.cache_part() {
            Self::Unlaid { widths } => Some(TextBounds::between(*widths)),
            Self::OneBody {
                flags, max_width, ..
            } if (*flags & BODY_FLAG_MEASURED) != 0 => {
                Some(TextBounds::between(compact_widths(*flags, *max_width)))
            }
            Self::Many(kept) => kept.measured_bounds(),
            _ => None,
        }
    }

    // The latest `PreparedTextLayout` in `Many`, when its stamp matches.
    pub(super) fn latest_layout(&self, now: LayoutStamp) -> Option<&Rc<PreparedTextLayout>> {
        match self.cache_part() {
            Self::Many(kept) => kept
                .layouts
                .first()
                .filter(|latest| latest.stamp == now)
                .map(|latest| &latest.layout),
            _ => None,
        }
    }

    // The latest `PreparedTextLayout` in `Many`, when it holds for `bounds`.
    pub(super) fn latest_held(
        &self,
        bounds: TextBounds,
        now: LayoutStamp,
    ) -> Option<&Rc<PreparedTextLayout>> {
        self.latest_layout(now)
            .filter(|layout| bounds.held_by(layout))
    }

    // The size of the latest `Many` layout, when its stamp matches.
    pub(super) fn latest_size(&self, now: LayoutStamp) -> Option<Size> {
        match self.cache_part() {
            Self::Many(kept) => kept
                .layouts
                .first()
                .filter(|latest| latest.stamp == now)
                .map(|latest| latest.layout.size()),
            _ => None,
        }
    }

    // The size the text takes in `bounds`, of a layout that breaks into the
    // same lines there; `None` when the cache holds none.
    pub(super) fn size_in(&self, bounds: TextBounds, now: LayoutStamp) -> Option<Size> {
        match self.cache_part() {
            Self::OneBody {
                flags,
                stamp,
                max_width,
                body,
            } if now.matches_short(*stamp)
                && bounds.max_height.to_bits() == f32::INFINITY.to_bits()
                && body.holds(compact_widths(*flags, *max_width), bounds.widths) =>
            {
                Some(compact_size(body, bounds.widths))
            }
            Self::Many(kept) => kept
                .layouts
                .iter()
                .find(|kept| kept.stamp == now && bounds.held_by(&kept.layout))
                .map(|kept| kept.layout.size_between(bounds.widths)),
            _ => None,
        }
    }

    // The size of the layout held for `bounds` and the max widths that keep
    // it; `None` when the cache holds none.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn find_kept(
        &self,
        bounds: TextBounds,
        now: LayoutStamp,
    ) -> Option<(Size, BoundRange)> {
        match self.cache_part() {
            Self::OneBody {
                flags,
                stamp,
                max_width,
                body,
            } if now.matches_short(*stamp) => {
                compact_kept_size_and_widths(body, *flags, *max_width, bounds)
            }
            Self::Many(kept) => kept.find_kept(bounds, now),
            _ => None,
        }
    }

    // The layout the node takes in `bounds`, of those held: the latest one,
    // which nothing else holds, realigned in place where it breaks into the
    // same lines there, as a width that animates asks for each frame, or one
    // that stands for the bounds as it is. `None` when none does.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn measure_in_cached(
        &mut self,
        bounds: TextBounds,
        now: LayoutStamp,
        align: TextAlign,
        lookup: HoldLookup,
    ) -> Option<CachedTextMeasure> {
        match self.cache_part_mut() {
            Self::OneBody {
                flags,
                stamp,
                max_width,
                body,
            } => {
                if !now.matches_short(*stamp)
                    || bounds.max_height.to_bits() != f32::INFINITY.to_bits()
                {
                    return None;
                }
                measure_one_body_cached((flags, max_width, body), bounds, align, lookup)
            }
            Self::Many(kept_layouts) => {
                let layout = kept_layouts.measure_in(bounds, now)?;
                let (size, alignment_lines) = (layout.size(), layout.alignment_lines());
                let kept = (lookup == HoldLookup::Find)
                    .then(|| kept_layouts.find_kept(bounds, now))
                    .flatten();
                Some(CachedTextMeasure {
                    size,
                    alignment_lines,
                    kept,
                })
            }
            _ => None,
        }
    }

    // Whether the cache holds a compact body whose layout also lives in the
    // shared `LayoutCache` (which holds no `Arc<RenderString>` of its own).
    #[inline]
    pub(super) fn has_cached_compact_body(&self) -> bool {
        matches!(
            self.cache_part(),
            Self::OneBody { body, .. } if body.is_in_shared_cache()
        )
    }

    fn unlaid(&self) -> Self {
        self.measured_bounds()
            .map_or(Self::Empty, |bounds| Self::Unlaid {
                widths: bounds.widths,
            })
    }

    // Drops the layouts of `replaced`, a text the node shows no more, and
    // keeps the widths it measured them between. They retire in the text
    // service of `context`.
    pub(super) fn retire(
        &mut self,
        replaced: Arc<RenderString>,
        context: Option<&crate::render_state::AppContext>,
    ) {
        let part = self.cache_part_mut();
        if let Self::Many(kept) = part {
            kept.retire(Some(replaced), context);
            return;
        }
        let unlaid = part.unlaid();
        match (std::mem::replace(part, unlaid), context) {
            (Self::OneBody { body, .. }, Some(context)) => context.text.retire_body(replaced, body),
            (_, Some(context)) => context.text.retire_render(replaced),
            _ => {}
        }
    }

    // Drops cached layouts after `self.text` was refilled in place, keeping
    // measured widths and borrowing `AppContext` only if a layout must retire.
    pub(super) fn retire_in_place(&mut self) {
        let part = self.cache_part_mut();
        if let Self::Many(kept) = part {
            if kept.layouts.is_empty() {
                if let Some(bounds) = kept.measured_bounds() {
                    kept.measured = Measured::Replaced {
                        widths: bounds.widths,
                    };
                }
                return;
            }
            let context = crate::render_state::current_app_context();
            kept.retire(None, context.as_deref());
            return;
        }
        let unlaid = part.unlaid();
        if let Self::OneBody { body, .. } = std::mem::replace(part, unlaid)
            && !body.is_in_shared_cache()
            && let Some(context) = crate::render_state::current_app_context()
        {
            context.text.retire_body_only(body);
        }
    }

    // The layout the full cache lets go for the next one: the oldest of those
    // whose size the node does not take.
    pub(super) fn pop_if_full(&mut self) -> Option<Rc<PreparedTextLayout>> {
        match self.cache_part_mut() {
            Self::Many(kept) => kept.pop_if_full(),
            _ => None,
        }
    }

    // Stores `body` inline in `OneBody`, computing its size, alignment lines,
    // and optional kept width range in a single body deref without re-matching
    // the cache or invoking drop glue on an `Empty`/`Unlaid` slot.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(super) fn set_one_body(
        &mut self,
        slot: InlineSlot,
        bounds: TextBounds,
        body: TextLayoutBody,
        mode: StoreMode,
    ) -> CachedTextMeasure {
        let max_width = bounds.widths.1;
        let (measured_bit, lookup) = match mode {
            StoreMode::Unmeasured => (0, HoldLookup::Skip),
            StoreMode::Measured(lookup) => (BODY_FLAG_MEASURED, lookup),
        };
        let summary = body.compact_summary();
        let alignment_lines =
            AlignmentLines::new(Some(summary.baselines.0), Some(summary.baselines.1));
        let fixed = (slot.flags & BODY_FLAG_FIXED_WIDTH) != 0;
        let exact = if summary.is_single && summary.content_width <= max_width {
            if !fixed && summary.widest <= summary.content_width {
                Some((BODY_FLAG_EXACT_CONTENT, summary.content_width))
            } else if fixed && summary.widest <= max_width {
                Some((BODY_FLAG_EXACT_MAX, max_width))
            } else {
                None
            }
        } else {
            None
        };
        let (flags, size, kept) = if let Some((exact_bit, width)) = exact {
            let size = Size::new(width, summary.height);
            let kept = (lookup == HoldLookup::Find).then_some((
                size,
                BoundRange {
                    low: width,
                    high: f32::INFINITY,
                },
            ));
            (slot.flags | exact_bit | measured_bit, size, kept)
        } else {
            let flags = slot.flags | measured_bit;
            (
                flags,
                compact_size(&body, compact_widths(flags, max_width)),
                kept_if_requested(&body, flags, max_width, bounds, lookup),
            )
        };
        let next = Self::OneBody {
            flags,
            stamp: slot.stamp,
            max_width,
            body,
        };
        let prev = std::mem::replace(self.cache_part_mut(), next);
        if matches!(prev, Self::Empty | Self::Unlaid { .. }) {
            std::mem::forget(prev);
        }
        CachedTextMeasure {
            size,
            alignment_lines,
            kept,
        }
    }

    // Takes out a live `OneBody` matching `now` so a cold caller can promote
    // it into `Many` without losing its `RareTextOptions` wrapper.
    #[cold]
    #[inline(never)]
    pub(super) fn take_live_inline_body(&mut self, now: LayoutStamp) -> Option<InlineBody> {
        let part = self.cache_part_mut();
        if !matches!(part, Self::OneBody { stamp, .. } if now.matches_short(*stamp)) {
            return None;
        }
        let Self::OneBody {
            flags,
            stamp,
            max_width,
            body,
        } = std::mem::take(part)
        else {
            return None;
        };
        Some(InlineBody {
            widths: compact_widths(flags, max_width),
            stamp: LayoutStamp(u32::from(stamp)),
            measured: Measured::of_flags(flags),
            body,
        })
    }

    // Replaces the inline slot with a single-entry `Many` holding a promoted
    // `PreparedTextLayout` (preserving whether it was measured).
    #[cold]
    #[inline(never)]
    pub(super) fn set_promoted_inline(
        &mut self,
        inline: InlineBody,
        layout: Rc<PreparedTextLayout>,
    ) {
        self.set_promoted_one_body(inline.widths.0, inline.stamp, inline.measured, layout);
    }

    #[cold]
    #[inline(never)]
    fn set_promoted_one_body(
        &mut self,
        min_width: f32,
        stamp: LayoutStamp,
        measured: Measured,
        layout: Rc<PreparedTextLayout>,
    ) {
        *self.cache_part_mut() = Self::Many(Box::new(KeptLayouts {
            layouts: smallvec![KeptLayout {
                min_width,
                stamp,
                layout,
            }],
            measured,
        }));
    }

    // Holds `layout` first in `Many` (used for multi-width, `ScaleDown`, or
    // finite `max_height` layouts).
    #[cold]
    #[inline(never)]
    pub(super) fn push_front_prepared(
        &mut self,
        min_width: f32,
        now: LayoutStamp,
        layout: Rc<PreparedTextLayout>,
    ) {
        let target = self.cache_part_mut();
        let newest = KeptLayout {
            min_width,
            stamp: now,
            layout,
        };
        *target = match std::mem::take(target) {
            Self::Many(mut kept) => {
                kept.push(newest);
                Self::Many(kept)
            }
            _ => Self::Many(Box::new(KeptLayouts {
                layouts: smallvec![newest],
                measured: Measured::Nothing,
            })),
        };
    }

    // Promotes the currently measured compact `OneBody` into `Many` once a
    // cold caller requests `measured_layout()`, preserving pointer identity.
    #[cold]
    #[inline(never)]
    pub(super) fn promote_measured_body(&mut self, layout: Rc<PreparedTextLayout>) {
        if let Self::OneBody {
            flags,
            stamp,
            max_width,
            ..
        } = *self.cache_part()
        {
            let widths = compact_widths(flags, max_width);
            self.set_promoted_one_body(
                widths.0,
                LayoutStamp(u32::from(stamp)),
                Measured::of_flags(flags),
                layout,
            );
        }
    }

    // Takes the newest `Many` layout as the one whose size the node takes.
    pub(super) fn measure_latest(&mut self) -> (Size, AlignmentLines) {
        match self.cache_part_mut() {
            Self::Many(kept) => {
                let layout = kept.measure_newest();
                (layout.size(), layout.alignment_lines())
            }
            _ => unreachable!("a Many layout is held before measure_latest runs"),
        }
    }
}

// Realigns `layout` in place when nothing else holds it and it breaks into
// the same lines in `bounds`; `false`, leaving it as it was, when not.
#[inline]
fn realign(layout: &mut Rc<PreparedTextLayout>, bounds: TextBounds) -> bool {
    layout.fitted_in(bounds.max_height)
        && Rc::get_mut(layout).is_some_and(|layout| {
            // Its style, equal to the node's, gives the alignment.
            let align = layout.visual_style.paragraph_style.text_align;
            layout.try_realign(bounds.widths, align)
        })
}
