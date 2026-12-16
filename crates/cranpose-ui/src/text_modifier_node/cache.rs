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

// Inline 1-entry cache for the dominant `min_width == 0.0` case: 24 B so
// `RefCell<TextLayoutCache>` fits in 32 B and `TextModifierNode` fits in 96 B.
#[derive(Debug, Default)]
pub(super) enum TextLayoutCache {
    #[default]
    Empty,
    OneZeroMin {
        max_widths: cranpose_ui_layout::BoundRange,
        stamp_tag: u32,
        layout: Rc<crate::text::PreparedTextLayout>,
    },
    #[expect(
        clippy::box_collection,
        reason = "keeps TextLayoutCache at 24 B so TextModifierNode stays 96 B"
    )]
    Many(Box<Vec<TextPreparedLayoutCacheEntry>>),
}

const _: () = assert!(
    size_of::<TextLayoutCache>() <= 24,
    "TextLayoutCache stays at most 24 B"
);

#[inline]
fn inline_keeps(
    max_widths: cranpose_ui_layout::BoundRange,
    stamp_tag: u32,
    layout: &crate::text::PreparedTextLayout,
    bounds: TextBounds,
    stamp: (u64, u32),
) -> bool {
    let (bound_min, bound_max) = bounds.widths;
    bound_min.to_bits() == 0
        && stamp_tag == pack_inline_stamp(stamp)
        && max_widths.contains(bound_max)
        && layout.fitted_in(bounds.max_height)
}

impl TextLayoutCache {
    #[inline]
    pub(super) fn latest_layout(&self) -> &Rc<crate::text::PreparedTextLayout> {
        match self {
            Self::OneZeroMin { layout, .. } => layout,
            Self::Many(entries) => &entries[0].layout,
            Self::Empty => unreachable!("prepared layout cache populated before read"),
        }
    }

    #[inline]
    pub(super) fn latest_keeps(&self, bounds: TextBounds, stamp: (u64, u32)) -> bool {
        match self {
            Self::Empty => false,
            Self::OneZeroMin {
                max_widths,
                stamp_tag,
                layout,
            } => inline_keeps(*max_widths, *stamp_tag, layout, bounds, stamp),
            Self::Many(entries) => entries.first().is_some_and(|e| e.keeps(bounds, stamp)),
        }
    }

    pub(super) fn latest_for_stamp(
        &self,
        stamp: (u64, u32),
    ) -> Option<&Rc<crate::text::PreparedTextLayout>> {
        match self {
            Self::Empty => None,
            Self::OneZeroMin {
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
        match self {
            Self::Empty => None,
            Self::OneZeroMin {
                max_widths,
                stamp_tag,
                layout,
            } => inline_keeps(*max_widths, *stamp_tag, layout, bounds, stamp)
                .then(|| (layout.size(), *max_widths)),
            Self::Many(entries) => entries
                .iter()
                .find(|entry| entry.keeps(bounds, stamp))
                .map(|entry| (entry.layout.size(), entry.max_widths)),
        }
    }

    pub(super) fn bring_kept(&mut self, bounds: TextBounds, stamp: (u64, u32)) -> bool {
        let widths = bounds.widths;
        match self {
            Self::Empty => false,
            Self::OneZeroMin {
                max_widths,
                stamp_tag,
                layout,
            } => {
                if *stamp_tag == pack_inline_stamp(stamp)
                    && widths.0.to_bits() == 0
                    && layout.fitted_in(bounds.max_height)
                    && let Some(prepared) = Rc::get_mut(layout)
                    && prepared
                        .try_realign(widths, prepared.visual_style.paragraph_style.text_align)
                {
                    *max_widths = prepared.max_widths_kept(0.0);
                    return true;
                }
                inline_keeps(*max_widths, *stamp_tag, layout, bounds, stamp)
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
        match self {
            Self::Empty => {}
            Self::OneZeroMin { .. } => *self = Self::Empty,
            Self::Many(entries) => entries.clear(),
        }
    }

    pub(super) fn pop_if_full(&mut self) -> Option<Rc<crate::text::PreparedTextLayout>> {
        match self {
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
        match std::mem::take(self) {
            Self::Empty if min_width.to_bits() == 0 => {
                let max_widths = layout.max_widths_kept(0.0);
                *self = Self::OneZeroMin {
                    max_widths,
                    stamp_tag: pack_inline_stamp(stamp),
                    layout,
                };
            }
            Self::Empty => {
                let entry = TextPreparedLayoutCacheEntry::new(min_width, stamp, layout);
                *self = Self::Many(Box::new(vec![entry]));
            }
            Self::OneZeroMin {
                max_widths,
                stamp_tag: _,
                layout: previous_layout,
            } => {
                let entry = TextPreparedLayoutCacheEntry::new(min_width, stamp, layout);
                let previous = TextPreparedLayoutCacheEntry {
                    min_width: 0.0,
                    max_widths,
                    text_generation: generation_tag(stamp.0),
                    font_scale_fingerprint: stamp.1,
                    layout: previous_layout,
                };
                *self = Self::Many(Box::new(vec![entry, previous]));
            }
            Self::Many(mut entries) => {
                let entry = TextPreparedLayoutCacheEntry::new(min_width, stamp, layout);
                entries.insert(0, entry);
                entries.truncate(PREPARED_LAYOUT_CACHE_CAPACITY);
                *self = Self::Many(entries);
            }
        }
    }

    pub(super) fn retire_into(
        &mut self,
        replaced: AnnotatedString,
        context: &crate::render_state::AppContext,
    ) {
        match self {
            Self::Empty => {
                context.text.retire(replaced, std::iter::empty());
            }
            Self::OneZeroMin { .. } => {
                let Self::OneZeroMin { layout, .. } = std::mem::take(self) else {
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
