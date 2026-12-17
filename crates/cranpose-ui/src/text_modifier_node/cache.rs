use std::rc::Rc;

use crate::{modifier::Size, text::AnnotatedString};

#[inline]
const fn generation_tag(generation: u64) -> u32 {
    let [b0, b1, b2, b3, ..] = generation.to_le_bytes();
    u32::from_le_bytes([b0, b1, b2, b3])
}

#[inline]
const fn pack_inline_stamp((text_generation, font_scale_fingerprint): (u64, u32)) -> u32 {
    let gen16 = (text_generation & 0xffff) as u32;
    let fp16 = (font_scale_fingerprint ^ (font_scale_fingerprint >> 16)) & 0xffff;
    gen16 | (fp16 << 16)
}

const PREPARED_LAYOUT_CACHE_CAPACITY: usize = 4;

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
}

#[derive(Clone, Debug)]
pub(super) struct TextPreparedLayoutCacheEntry {
    min_width: f32,
    // The max widths at which the text laid out from `min_width` gives
    // `layout` again.
    max_widths: cranpose_ui_layout::BoundRange,
    text_generation: u32,
    font_scale_fingerprint: u32,
    layout: Rc<crate::text::PreparedTextLayout>,
}

impl TextPreparedLayoutCacheEntry {
    pub(super) fn new(
        min_width: f32,
        (text_generation, font_scale_fingerprint): (u64, u32),
        layout: Rc<crate::text::PreparedTextLayout>,
    ) -> Self {
        Self {
            min_width,
            max_widths: layout.max_widths_kept(min_width),
            text_generation: generation_tag(text_generation),
            font_scale_fingerprint,
            layout,
        }
    }

    #[inline]
    fn matches_stamp(&self, (text_generation, font_scale_fingerprint): (u64, u32)) -> bool {
        self.text_generation == generation_tag(text_generation)
            && self.font_scale_fingerprint == font_scale_fingerprint
    }

    // Whether the layout stands for the text laid out in `bounds` as it is:
    // its lines and size the same.
    fn keeps(&self, bounds: TextBounds, stamp: (u64, u32)) -> bool {
        let (min_width, max_width) = bounds.widths;
        self.min_width.to_bits() == min_width.to_bits()
            && self.matches_stamp(stamp)
            && self.max_widths.contains(max_width)
            && self.layout.fitted_in(bounds.max_height)
    }
}

#[derive(Debug)]
pub(super) struct RareTextCache {
    pub(super) rare: super::RareTextOptions,
    pub(super) cache: TextLayoutCache,
}

// Inline 1-entry cache for the dominant `min_width == 0.0` and tight
// (`min_width == max_width`) cases: 16 B so `Cell<TextLayoutCache>` fits in
// 16 B and `TextModifierNode` fits in 48 B. Rare text options share the same
// discriminant via `WithRare`.
#[derive(Debug, Default)]
pub(super) enum TextLayoutCache {
    #[default]
    Empty,
    One {
        stamp_tag: u32,
        fixed_width: bool,
        layout: Rc<crate::text::PreparedTextLayout>,
    },
    #[expect(
        clippy::box_collection,
        reason = "keeps TextLayoutCache at 16 B so TextModifierNode stays 48 B"
    )]
    Many(Box<Vec<TextPreparedLayoutCacheEntry>>),
    WithRare(Box<RareTextCache>),
}

const _: () = assert!(
    size_of::<TextLayoutCache>() <= 16,
    "TextLayoutCache stays at most 16 B"
);

#[inline]
fn inline_keeps(
    cached_min_width: f32,
    stamp_tag: u32,
    layout: &crate::text::PreparedTextLayout,
    bounds: TextBounds,
    stamp: (u64, u32),
) -> bool {
    let (bound_min, bound_max) = bounds.widths;
    bound_min.to_bits() == cached_min_width.to_bits()
        && stamp_tag == pack_inline_stamp(stamp)
        && layout.fitted_in(bounds.max_height)
        && layout.max_widths_kept(cached_min_width).contains(bound_max)
}

impl TextLayoutCache {
    pub(super) fn from_rare(rare: Option<Box<super::RareTextOptions>>) -> Self {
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
    pub(super) fn rare(&self) -> Option<&super::RareTextOptions> {
        match self {
            Self::WithRare(boxed) => Some(&boxed.rare),
            _ => None,
        }
    }

    #[inline]
    pub(super) fn rare_mut(&mut self) -> Option<&mut super::RareTextOptions> {
        match self {
            Self::WithRare(boxed) => Some(&mut boxed.rare),
            _ => None,
        }
    }

    pub(super) fn replace_rare(&mut self, rare: Option<Box<super::RareTextOptions>>) {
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

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        matches!(self.cache_part(), Self::Empty)
    }

    #[inline]
    pub(super) fn inline_measured_widths(&self) -> Option<(f32, f32)> {
        match self.cache_part() {
            Self::One {
                fixed_width,
                layout,
                ..
            } => {
                let max = layout.max_width();
                Some((if *fixed_width { max } else { 0.0 }, max))
            }
            _ => None,
        }
    }

    #[inline]
    pub(super) fn latest_layout(&self) -> &Rc<crate::text::PreparedTextLayout> {
        match self.cache_part() {
            Self::One { layout, .. } => layout,
            Self::Many(entries) => &entries[0].layout,
            Self::Empty | Self::WithRare(_) => {
                unreachable!("prepared layout cache populated before read")
            }
        }
    }

    #[inline]
    pub(super) fn latest_keeps(&self, bounds: TextBounds, stamp: (u64, u32)) -> bool {
        match self.cache_part() {
            Self::Empty | Self::WithRare(_) => false,
            Self::One {
                stamp_tag,
                fixed_width,
                layout,
            } => {
                let cached_min = if *fixed_width {
                    layout.max_width()
                } else {
                    0.0
                };
                inline_keeps(cached_min, *stamp_tag, layout, bounds, stamp)
            }
            Self::Many(entries) => entries.first().is_some_and(|e| e.keeps(bounds, stamp)),
        }
    }

    pub(super) fn latest_for_stamp(
        &self,
        stamp: (u64, u32),
    ) -> Option<&Rc<crate::text::PreparedTextLayout>> {
        match self.cache_part() {
            Self::Empty | Self::WithRare(_) => None,
            Self::One {
                stamp_tag, layout, ..
            } => (*stamp_tag == pack_inline_stamp(stamp)).then_some(layout),
            Self::Many(entries) => entries
                .first()
                .filter(|entry| entry.matches_stamp(stamp))
                .map(|entry| &entry.layout),
        }
    }

    pub(super) fn find_kept(
        &self,
        bounds: TextBounds,
        stamp: (u64, u32),
    ) -> Option<(Size, cranpose_ui_layout::BoundRange)> {
        let (cached_min, stamp_tag, layout) = match self.cache_part() {
            Self::Empty | Self::WithRare(_) => return None,
            Self::One {
                stamp_tag,
                fixed_width,
                layout,
            } => (
                if *fixed_width {
                    layout.max_width()
                } else {
                    0.0
                },
                *stamp_tag,
                layout,
            ),
            Self::Many(entries) => {
                return entries
                    .iter()
                    .find(|entry| entry.keeps(bounds, stamp))
                    .map(|entry| (entry.layout.size(), entry.max_widths));
            }
        };
        let (bound_min, bound_max) = bounds.widths;
        if bound_min.to_bits() != cached_min.to_bits()
            || stamp_tag != pack_inline_stamp(stamp)
            || !layout.fitted_in(bounds.max_height)
        {
            return None;
        }
        let max_widths = layout.max_widths_kept(cached_min);
        max_widths
            .contains(bound_max)
            .then(|| (layout.size(), max_widths))
    }

    pub(super) fn bring_kept(&mut self, bounds: TextBounds, stamp: (u64, u32)) -> bool {
        let widths = bounds.widths;
        match self.cache_part_mut() {
            Self::Empty | Self::WithRare(_) => false,
            Self::One {
                stamp_tag,
                fixed_width,
                layout,
            } => {
                let can_realign = if *fixed_width {
                    widths.0.to_bits() != 0 && widths.0.to_bits() == widths.1.to_bits()
                } else {
                    widths.0.to_bits() == 0
                };
                if can_realign
                    && *stamp_tag == pack_inline_stamp(stamp)
                    && layout.fitted_in(bounds.max_height)
                    && let Some(prepared) = Rc::get_mut(layout)
                    && prepared
                        .try_realign(widths, prepared.visual_style.paragraph_style.text_align)
                {
                    return true;
                }
                let cached_min = if *fixed_width {
                    layout.max_width()
                } else {
                    0.0
                };
                inline_keeps(cached_min, *stamp_tag, layout, bounds, stamp)
            }
            Self::Many(entries) => {
                let Some(latest) = entries.first_mut() else {
                    return false;
                };
                if latest.matches_stamp(stamp)
                    && latest.layout.fitted_in(bounds.max_height)
                    && let Some(prepared) = Rc::get_mut(&mut latest.layout)
                    && prepared
                        .try_realign(widths, prepared.visual_style.paragraph_style.text_align)
                {
                    latest.min_width = widths.0;
                    latest.max_widths = prepared.max_widths_kept(widths.0);
                    return true;
                }
                let Some(index) = entries.iter().position(|entry| entry.keeps(bounds, stamp))
                else {
                    return false;
                };
                if index > 0 {
                    let hit = entries.remove(index);
                    entries.insert(0, hit);
                }
                true
            }
        }
    }

    pub(super) fn clear(&mut self) {
        let target = self.cache_part_mut();
        match target {
            Self::Empty | Self::WithRare(_) => {}
            Self::One { .. } => *target = Self::Empty,
            Self::Many(entries) => entries.clear(),
        }
    }

    pub(super) fn pop_if_full(&mut self) -> Option<Rc<crate::text::PreparedTextLayout>> {
        match self.cache_part_mut() {
            Self::Many(entries) if entries.len() >= PREPARED_LAYOUT_CACHE_CAPACITY => {
                entries.pop().map(|entry| entry.layout)
            }
            _ => None,
        }
    }

    pub(super) fn push_front(
        &mut self,
        min_width: f32,
        stamp: (u64, u32),
        layout: Rc<crate::text::PreparedTextLayout>,
    ) {
        let target = self.cache_part_mut();
        match std::mem::take(target) {
            Self::Empty
                if min_width.to_bits() == 0
                    || min_width.to_bits() == layout.max_width().to_bits() =>
            {
                *target = Self::One {
                    stamp_tag: pack_inline_stamp(stamp),
                    fixed_width: min_width.to_bits() != 0,
                    layout,
                };
            }
            Self::Empty => {
                let entry = TextPreparedLayoutCacheEntry::new(min_width, stamp, layout);
                *target = Self::Many(Box::new(vec![entry]));
            }
            Self::One {
                fixed_width,
                layout: previous_layout,
                ..
            } => {
                let prev_min = if fixed_width {
                    previous_layout.max_width()
                } else {
                    0.0
                };
                let entry = TextPreparedLayoutCacheEntry::new(min_width, stamp, layout);
                let previous = TextPreparedLayoutCacheEntry::new(prev_min, stamp, previous_layout);
                *target = Self::Many(Box::new(vec![entry, previous]));
            }
            Self::Many(mut entries) => {
                let entry = TextPreparedLayoutCacheEntry::new(min_width, stamp, layout);
                entries.insert(0, entry);
                entries.truncate(PREPARED_LAYOUT_CACHE_CAPACITY);
                *target = Self::Many(entries);
            }
            Self::WithRare(_) => unreachable!("nested WithRare in TextLayoutCache"),
        }
    }

    pub(super) fn retire_into(
        &mut self,
        replaced: AnnotatedString,
        context: &crate::render_state::AppContext,
    ) {
        let target = self.cache_part_mut();
        match target {
            Self::Empty | Self::WithRare(_) => {
                context.text.retire(replaced, std::iter::empty());
            }
            Self::One { .. } => {
                let Self::One { layout, .. } = std::mem::take(target) else {
                    return;
                };
                context.text.retire(replaced, std::iter::once(layout));
            }
            Self::Many(entries) => {
                context
                    .text
                    .retire(replaced, entries.drain(..).map(|entry| entry.layout));
            }
        }
    }
}
