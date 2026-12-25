use std::rc::Rc;

use cranpose_text::{CompactMeasure, CompactWidthUpdate, TextAlign, TextLayoutBody};
use smallvec::{SmallVec, smallvec};

use super::RareTextOptions;
use crate::{
    modifier::Size,
    text::{
        AnnotatedString, PreparedTextLayout,
        measure::{CompactLayout, ShapedGlyphSource},
    },
};

const BODY_FLAG_FIXED_WIDTH: u8 = 1 << 0;
const BODY_FLAG_MEASURED: u8 = 1 << 1;
const BODY_FLAG_IN_CACHE: u8 = 1 << 2;

// A cached layout entry borrowed from `TextLayoutCache` without forcing an
// `Rc<PreparedTextLayout>` allocation.
pub(super) enum MeasuredEntry<'a> {
    Compact {
        widths: (f32, f32),
        body: &'a TextLayoutBody,
    },
    Prepared(&'a Rc<PreparedTextLayout>),
}

impl MeasuredEntry<'_> {
    #[inline]
    pub(super) fn size(&self) -> Size {
        match self {
            Self::Compact { widths, body } => compact_size(body, *widths),
            Self::Prepared(layout) => layout.size(),
        }
    }

    #[inline]
    pub(super) fn alignment_lines(&self) -> cranpose_ui_layout::AlignmentLines {
        match self {
            Self::Compact { body, .. } => compact_alignment_lines(body),
            Self::Prepared(layout) => layout.alignment_lines(),
        }
    }
}

pub(super) enum LatestHeld<'a> {
    Compact {
        body: &'a TextLayoutBody,
        in_cache: bool,
    },
    Prepared(&'a Rc<PreparedTextLayout>),
}

pub(super) enum EvictedLayout {
    Compact(TextLayoutBody),
    Prepared(Rc<PreparedTextLayout>),
}

#[inline]
fn compact_alignment_lines(body: &TextLayoutBody) -> cranpose_ui_layout::AlignmentLines {
    let (first, last) = body.baselines();
    cranpose_ui_layout::AlignmentLines::new(Some(first), Some(last))
}

#[inline]
fn compact_size(body: &TextLayoutBody, (min_width, max_width): (f32, f32)) -> Size {
    Size::new(
        body.width_between(min_width, max_width).min(max_width),
        body.height(),
    )
}

#[inline]
fn compact_kept_size_and_widths(
    body: &TextLayoutBody,
    (min_width, max_width): (f32, f32),
    bounds: TextBounds,
) -> Option<(Size, cranpose_ui_layout::BoundRange)> {
    if bounds.widths.0.to_bits() != min_width.to_bits()
        || bounds.max_height.to_bits() != f32::INFINITY.to_bits()
    {
        return None;
    }
    let (width, (low, high)) = body.kept_width_range((min_width, max_width));
    let max_widths = if max_width < width {
        cranpose_ui_layout::BoundRange::exactly(max_width)
    } else {
        cranpose_ui_layout::BoundRange {
            low: low.max(width),
            high,
        }
    };
    max_widths
        .contains(bounds.widths.1)
        .then_some((Size::new(width.min(max_width), body.height()), max_widths))
}

#[inline]
fn compact_widths(flags: u8, max_width: f32) -> (f32, f32) {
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
) -> Option<cranpose_ui_layout::BoundRange> {
    if bounds.widths.0.to_bits() != min_width.to_bits() || !layout.fitted_in(bounds.max_height) {
        return None;
    }
    let max_widths = layout.max_widths_kept(min_width);
    max_widths.contains(bounds.widths.1).then_some(max_widths)
}

#[derive(Debug)]
enum KeptItem {
    Compact {
        max_width: f32,
        in_cache: bool,
        body: TextLayoutBody,
    },
    Prepared(Rc<PreparedTextLayout>),
}

// One of the layouts of a text that keeps several.
#[derive(Debug)]
pub(super) struct KeptLayout {
    min_width: f32,
    stamp: LayoutStamp,
    item: KeptItem,
}

impl KeptLayout {
    fn as_entry(&self) -> MeasuredEntry<'_> {
        match &self.item {
            KeptItem::Compact {
                max_width, body, ..
            } => MeasuredEntry::Compact {
                widths: (self.min_width, *max_width),
                body,
            },
            KeptItem::Prepared(layout) => MeasuredEntry::Prepared(layout),
        }
    }

    fn bounds(&self) -> TextBounds {
        match &self.item {
            KeptItem::Compact { max_width, .. } => {
                TextBounds::between((self.min_width, *max_width))
            }
            KeptItem::Prepared(layout) => TextBounds::of(layout, self.min_width),
        }
    }

    fn held_by(&self, bounds: TextBounds) -> bool {
        match &self.item {
            KeptItem::Compact {
                max_width, body, ..
            } => {
                bounds.max_height.to_bits() == f32::INFINITY.to_bits()
                    && body.holds((self.min_width, *max_width), bounds.widths)
            }
            KeptItem::Prepared(layout) => bounds.held_by(layout),
        }
    }

    fn size_between(&self, widths: (f32, f32)) -> Size {
        match &self.item {
            KeptItem::Compact { body, .. } => compact_size(body, widths),
            KeptItem::Prepared(layout) => layout.size_between(widths),
        }
    }

    fn kept_size_and_widths(
        &self,
        bounds: TextBounds,
        now: LayoutStamp,
    ) -> Option<(Size, cranpose_ui_layout::BoundRange)> {
        if self.stamp != now {
            return None;
        }
        match &self.item {
            KeptItem::Compact {
                max_width, body, ..
            } => compact_kept_size_and_widths(body, (self.min_width, *max_width), bounds),
            KeptItem::Prepared(layout) => {
                Some((layout.size(), kept_widths(layout, self.min_width, bounds)?))
            }
        }
    }

    fn into_evicted(self) -> EvictedLayout {
        match self.item {
            KeptItem::Compact { body, .. } => EvictedLayout::Compact(body),
            KeptItem::Prepared(layout) => EvictedLayout::Prepared(layout),
        }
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

    fn measured_mut(&mut self) -> Option<&mut KeptLayout> {
        match self.measured {
            Measured::Kept(at) => self.layouts.get_mut(usize::from(at)),
            _ => None,
        }
    }

    // What the node measured its text in last; `None` when it never did.
    fn measured_bounds(&self) -> Option<TextBounds> {
        match self.measured {
            Measured::Replaced { widths } => Some(TextBounds::between(widths)),
            _ => self.measured().map(KeptLayout::bounds),
        }
    }

    // Marks the newest layout as the one whose size the node takes.
    fn mark_newest_measured(&mut self) {
        self.measured = Measured::Kept(0);
    }

    // Takes the newest layout as the one whose size the node takes.
    fn measure_newest(&mut self) -> MeasuredEntry<'_> {
        self.measured = Measured::Kept(0);
        self.layouts[0].as_entry()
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
        replaced: AnnotatedString,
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
                match kept.item {
                    KeptItem::Compact { in_cache: true, .. } => {
                        kept_string = true;
                    }
                    KeptItem::Compact {
                        in_cache: false,
                        body,
                        ..
                    } => {
                        context.text.retire_body_only(body);
                    }
                    KeptItem::Prepared(layout) => {
                        kept_string |= context.text.retire_prepared(&replaced, layout);
                    }
                }
            }
        }
        if !kept_string && let Some(context) = context {
            context.text.retire_text(replaced);
        }
    }

    // The oldest of the layouts whose size the node does not take, let go
    // when as many are held as may be.
    fn pop_if_full(&mut self) -> Option<EvictedLayout> {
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
        Some(self.layouts.remove(oldest).into_evicted())
    }

    // `TextLayoutCache::measure_in` among these layouts, of which it brings
    // the one it takes first. Out of line: most nodes hold one.
    #[inline(never)]
    fn measure_in(
        &mut self,
        bounds: TextBounds,
        now: LayoutStamp,
        align: TextAlign,
    ) -> Option<(Size, cranpose_ui_layout::AlignmentLines)> {
        let latest = self.layouts.first_mut()?;
        if latest.stamp == now {
            match &mut latest.item {
                KeptItem::Compact {
                    max_width, body, ..
                } if bounds.max_height.to_bits() == f32::INFINITY.to_bits() => {
                    let current = (latest.min_width, *max_width);
                    if current.0.to_bits() == bounds.widths.0.to_bits()
                        && current.1.to_bits() == bounds.widths.1.to_bits()
                    {
                        self.measured = Measured::Kept(0);
                        return Some((compact_size(body, current), compact_alignment_lines(body)));
                    }
                    match body.try_measure_in_place(
                        current,
                        bounds.widths,
                        CompactWidthUpdate::Allow,
                        align,
                    ) {
                        CompactMeasure::Aligned(width) => {
                            latest.min_width = bounds.widths.0;
                            *max_width = bounds.widths.1;
                            self.measured = Measured::Kept(0);
                            return Some((
                                Size::new(width, body.height()),
                                compact_alignment_lines(body),
                            ));
                        }
                        CompactMeasure::Kept(width) => {
                            self.measured = Measured::Kept(0);
                            return Some((
                                Size::new(width, body.height()),
                                compact_alignment_lines(body),
                            ));
                        }
                        CompactMeasure::Missed => {}
                    }
                }
                KeptItem::Prepared(layout) => {
                    if realign(layout, bounds) {
                        latest.min_width = bounds.widths.0;
                        self.measured = Measured::Kept(0);
                        return Some((layout.size(), layout.alignment_lines()));
                    }
                }
                _ => {}
            }
        }
        let index = self
            .layouts
            .iter()
            .position(|kept| kept.kept_size_and_widths(bounds, now).is_some())?;
        self.layouts[..=index].rotate_right(1);
        let entry = self.measure_newest();
        Some((entry.size(), entry.alignment_lines()))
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
            } if (*flags & BODY_FLAG_MEASURED) != 0 && u32::from(*stamp) == now.0 => {
                Some(MeasuredEntry::Compact {
                    widths: compact_widths(*flags, *max_width),
                    body,
                })
            }
            Self::Many(kept) => kept
                .measured()
                .filter(|kept| kept.stamp == now)
                .map(KeptLayout::as_entry),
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

    // The shaped glyphs of the layout asked for last, when its stamp matches.
    pub(super) fn latest_shaped(&self, now: LayoutStamp) -> Option<ShapedGlyphSource<'_>> {
        match self.cache_part() {
            Self::OneBody { stamp, body, .. } => {
                (u32::from(*stamp) == now.0).then_some(ShapedGlyphSource::Body(body))
            }
            Self::Many(kept) => kept
                .layouts
                .first()
                .filter(|latest| latest.stamp == now)
                .map(|latest| match &latest.item {
                    KeptItem::Compact { body, .. } => ShapedGlyphSource::Body(body),
                    KeptItem::Prepared(layout) => ShapedGlyphSource::Layout(&layout.layout),
                }),
            _ => None,
        }
    }

    // The size of the layout asked for last, when its stamp matches.
    pub(super) fn latest_size(&self, now: LayoutStamp) -> Option<Size> {
        match self.cache_part() {
            Self::OneBody {
                flags,
                stamp,
                max_width,
                body,
            } => (u32::from(*stamp) == now.0)
                .then(|| compact_size(body, compact_widths(*flags, *max_width))),
            Self::Many(kept) => kept
                .layouts
                .first()
                .filter(|latest| latest.stamp == now)
                .map(|latest| latest.as_entry().size()),
            _ => None,
        }
    }

    // The latest layout, when it breaks into the same lines in `bounds`.
    pub(super) fn latest_held(
        &self,
        bounds: TextBounds,
        now: LayoutStamp,
    ) -> Option<LatestHeld<'_>> {
        match self.cache_part() {
            Self::OneBody {
                flags,
                stamp,
                max_width,
                body,
            } if u32::from(*stamp) == now.0
                && bounds.max_height.to_bits() == f32::INFINITY.to_bits()
                && body.holds(compact_widths(*flags, *max_width), bounds.widths) =>
            {
                Some(LatestHeld::Compact {
                    body,
                    in_cache: (*flags & BODY_FLAG_IN_CACHE) != 0,
                })
            }
            Self::Many(kept) => kept
                .layouts
                .first()
                .filter(|latest| latest.stamp == now && latest.held_by(bounds))
                .map(|latest| match &latest.item {
                    KeptItem::Compact { body, in_cache, .. } => LatestHeld::Compact {
                        body,
                        in_cache: *in_cache,
                    },
                    KeptItem::Prepared(layout) => LatestHeld::Prepared(layout),
                }),
            _ => None,
        }
    }

    // The size the text takes in `bounds`, of a layout that breaks into the
    // same lines there; `None` when the cache holds none.
    pub(super) fn size_in(&self, bounds: TextBounds, now: LayoutStamp) -> Option<Size> {
        match self.cache_part() {
            Self::Many(kept) => kept
                .layouts
                .iter()
                .find(|kept| kept.stamp == now && kept.held_by(bounds))
                .map(|kept| kept.size_between(bounds.widths)),
            _ => match self.latest_held(bounds, now)? {
                LatestHeld::Compact { body, .. } => Some(compact_size(body, bounds.widths)),
                LatestHeld::Prepared(layout) => Some(layout.size_between(bounds.widths)),
            },
        }
    }

    // The size of the layout held for `bounds` and the max widths that keep
    // it; `None` when the cache holds none.
    #[inline]
    pub(super) fn find_kept(
        &self,
        bounds: TextBounds,
        now: LayoutStamp,
    ) -> Option<(Size, cranpose_ui_layout::BoundRange)> {
        match self.cache_part() {
            Self::OneBody {
                flags,
                stamp,
                max_width,
                body,
            } if u32::from(*stamp) == now.0 => {
                compact_kept_size_and_widths(body, compact_widths(*flags, *max_width), bounds)
            }
            Self::Many(kept) => kept
                .layouts
                .iter()
                .find_map(|kept| kept.kept_size_and_widths(bounds, now)),
            _ => None,
        }
    }

    // The layout the node takes in `bounds`, of those held: the latest one,
    // which nothing else holds, realigned in place where it breaks into the
    // same lines there, as a width that animates asks for each frame, or one
    // that stands for the bounds as it is. `None` when none does.
    #[inline]
    pub(super) fn measure_in(
        &mut self,
        bounds: TextBounds,
        now: LayoutStamp,
        align: TextAlign,
    ) -> Option<(Size, cranpose_ui_layout::AlignmentLines)> {
        match self.cache_part_mut() {
            Self::OneBody {
                flags,
                stamp,
                max_width,
                body,
            } => {
                if u32::from(*stamp) != now.0
                    || bounds.max_height.to_bits() != f32::INFINITY.to_bits()
                {
                    return None;
                }
                let current = compact_widths(*flags, *max_width);
                if current.0.to_bits() == bounds.widths.0.to_bits()
                    && current.1.to_bits() == bounds.widths.1.to_bits()
                {
                    *flags |= BODY_FLAG_MEASURED;
                    return Some((compact_size(body, current), compact_alignment_lines(body)));
                }
                let next_fixed = inline_kind(bounds.widths);
                let update = if next_fixed.is_some() {
                    CompactWidthUpdate::Allow
                } else {
                    CompactWidthUpdate::Keep
                };
                match body.try_measure_in_place(current, bounds.widths, update, align) {
                    CompactMeasure::Aligned(width) => {
                        *max_width = bounds.widths.1;
                        if next_fixed == Some(true) {
                            *flags |= BODY_FLAG_FIXED_WIDTH;
                        } else {
                            *flags &= !BODY_FLAG_FIXED_WIDTH;
                        }
                        *flags |= BODY_FLAG_MEASURED;
                        Some((
                            Size::new(width, body.height()),
                            compact_alignment_lines(body),
                        ))
                    }
                    CompactMeasure::Kept(width) => {
                        *flags |= BODY_FLAG_MEASURED;
                        Some((
                            Size::new(width, body.height()),
                            compact_alignment_lines(body),
                        ))
                    }
                    CompactMeasure::Missed => None,
                }
            }
            Self::Many(kept) => kept.measure_in(bounds, now, align),
            _ => None,
        }
    }

    // Whether the cache holds a compact body whose layout also lives in the
    // shared `LayoutCache` (which holds no `Arc<RenderString>` of its own).
    #[inline]
    pub(super) fn has_cached_compact_body(&self) -> bool {
        match self.cache_part() {
            Self::OneBody { flags, .. } => (*flags & BODY_FLAG_IN_CACHE) != 0,
            Self::Many(kept) => kept
                .layouts
                .iter()
                .any(|entry| matches!(entry.item, KeptItem::Compact { in_cache: true, .. })),
            _ => false,
        }
    }

    // Drops the layouts of `replaced`, a text the node shows no more, and
    // keeps the widths it measured them between. They retire in the text
    // service of `context`.
    pub(super) fn retire(
        &mut self,
        replaced: AnnotatedString,
        context: Option<&crate::render_state::AppContext>,
    ) {
        let part = self.cache_part_mut();
        if let Self::Many(kept) = part {
            kept.retire(replaced, context);
            return;
        }
        let unlaid = part
            .measured_bounds()
            .map_or(Self::Empty, |bounds| Self::Unlaid {
                widths: bounds.widths,
            });
        match std::mem::replace(part, unlaid) {
            Self::OneBody { flags, body, .. } => {
                if (flags & BODY_FLAG_IN_CACHE) == 0
                    && let Some(context) = context
                {
                    context.text.retire_body(replaced, body);
                }
            }
            _ => {
                if let Some(context) = context {
                    context.text.retire_text(replaced);
                }
            }
        }
    }

    // The layout the full cache lets go for the next one: the oldest of those
    // whose size the node does not take.
    pub(super) fn pop_if_full(&mut self) -> Option<EvictedLayout> {
        match self.cache_part_mut() {
            Self::Many(kept) => kept.pop_if_full(),
            _ => None,
        }
    }

    // Holds a compact `body` laid out between `widths` first, inline in
    // `OneBody` when the cache is empty and `widths`/`now` fit, or in `Many`
    // without allocating an `Rc<PreparedTextLayout>`.
    #[inline]
    pub(super) fn push_front_compact(
        &mut self,
        widths: (f32, f32),
        now: LayoutStamp,
        compact: CompactLayout,
    ) {
        let target = self.cache_part_mut();
        if matches!(target, Self::Empty | Self::Unlaid { .. })
            && let Some(fixed_width) = inline_kind(widths)
            && let Ok(stamp) = u16::try_from(now.0)
        {
            let mut flags = if fixed_width {
                BODY_FLAG_FIXED_WIDTH
            } else {
                0
            };
            if compact.in_cache {
                flags |= BODY_FLAG_IN_CACHE;
            }
            *target = Self::OneBody {
                flags,
                stamp,
                max_width: widths.1,
                body: compact.body,
            };
            return;
        }
        self.push_front_many(
            widths.0,
            now,
            KeptItem::Compact {
                max_width: widths.1,
                in_cache: compact.in_cache,
                body: compact.body,
            },
        );
    }

    // Holds a `PreparedTextLayout` first (`ScaleDown` / finite `max_height`).
    #[cold]
    #[inline(never)]
    pub(super) fn push_front_prepared(
        &mut self,
        min_width: f32,
        now: LayoutStamp,
        layout: Rc<PreparedTextLayout>,
    ) {
        self.push_front_many(min_width, now, KeptItem::Prepared(layout));
    }

    #[cold]
    #[inline(never)]
    fn push_front_many(&mut self, min_width: f32, now: LayoutStamp, item: KeptItem) {
        let target = self.cache_part_mut();
        let newest = KeptLayout {
            min_width,
            stamp: now,
            item,
        };
        *target = match std::mem::take(target) {
            Self::Many(mut kept) => {
                kept.push(newest);
                Self::Many(kept)
            }
            Self::OneBody {
                flags,
                stamp,
                max_width,
                body,
            } => {
                let prev_widths = compact_widths(flags, max_width);
                let previous = KeptLayout {
                    min_width: prev_widths.0,
                    stamp: LayoutStamp(u32::from(stamp)),
                    item: KeptItem::Compact {
                        max_width: prev_widths.1,
                        in_cache: (flags & BODY_FLAG_IN_CACHE) != 0,
                        body,
                    },
                };
                Self::Many(Box::new(KeptLayouts {
                    layouts: smallvec![newest, previous],
                    measured: if (flags & BODY_FLAG_MEASURED) != 0 {
                        Measured::Kept(1)
                    } else {
                        Measured::Nothing
                    },
                }))
            }
            _ => Self::Many(Box::new(KeptLayouts {
                layouts: smallvec![newest],
                measured: Measured::Nothing,
            })),
        };
    }

    // Promotes the currently measured compact entry into an owned
    // `Rc<PreparedTextLayout>` once a cold caller requests `measured_layout()`,
    // preserving pointer identity across repeated calls.
    #[cold]
    #[inline(never)]
    pub(super) fn promote_measured_body(&mut self, layout: Rc<PreparedTextLayout>) {
        let target = self.cache_part_mut();
        match target {
            Self::OneBody {
                flags,
                stamp,
                max_width,
                ..
            } => {
                let widths = compact_widths(*flags, *max_width);
                let measured = (*flags & BODY_FLAG_MEASURED) != 0;
                *target = Self::Many(Box::new(KeptLayouts {
                    layouts: smallvec![KeptLayout {
                        min_width: widths.0,
                        stamp: LayoutStamp(u32::from(*stamp)),
                        item: KeptItem::Prepared(layout),
                    }],
                    measured: if measured {
                        Measured::Kept(0)
                    } else {
                        Measured::Nothing
                    },
                }));
            }
            Self::Many(kept) => {
                if let Some(measured) = kept.measured_mut() {
                    measured.item = KeptItem::Prepared(layout);
                }
            }
            _ => {}
        }
    }

    // Marks the layout held first as the one whose size the node takes.
    pub(super) fn mark_latest_measured(&mut self) {
        match self.cache_part_mut() {
            Self::OneBody { flags, .. } => *flags |= BODY_FLAG_MEASURED,
            Self::Many(kept) => kept.mark_newest_measured(),
            _ => unreachable!("a layout is held before the node takes it"),
        }
    }

    // Takes the layout held first as the one whose size the node takes.
    pub(super) fn measure_latest(&mut self) -> (Size, cranpose_ui_layout::AlignmentLines) {
        match self.cache_part_mut() {
            Self::OneBody {
                flags,
                max_width,
                body,
                ..
            } => {
                *flags |= BODY_FLAG_MEASURED;
                let widths = compact_widths(*flags, *max_width);
                (compact_size(body, widths), compact_alignment_lines(body))
            }
            Self::Many(kept) => {
                let entry = kept.measure_newest();
                (entry.size(), entry.alignment_lines())
            }
            _ => unreachable!("a layout is held before the node takes it"),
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
