use std::rc::Rc;

use crate::{modifier::Size, text::AnnotatedString};

#[inline]
const fn generation_tag(generation: u64) -> u32 {
    let [b0, b1, b2, b3, ..] = generation.to_le_bytes();
    u32::from_le_bytes([b0, b1, b2, b3])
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

// Inline 1-entry cache with flattened fields so the discriminant shares
// the 4-byte alignment padding: 32 B instead of `SmallVec<[_; 1]>`'s 40 B.
#[derive(Debug, Default)]
pub(super) enum TextLayoutCache {
    #[default]
    Empty,
    One {
        min_width: f32,
        max_widths: cranpose_ui_layout::BoundRange,
        text_generation: u32,
        font_scale_fingerprint: u32,
        layout: Rc<crate::text::PreparedTextLayout>,
    },
    Many(Vec<TextPreparedLayoutCacheEntry>),
}

const _: () = assert!(
    size_of::<TextLayoutCache>() <= 32,
    "TextLayoutCache stays at most 32 B"
);

fn entry_matches_stamp(
    text_generation: u32,
    font_scale_fingerprint: u32,
    stamp: (u64, u32),
) -> bool {
    text_generation == generation_tag(stamp.0) && font_scale_fingerprint == stamp.1
}

fn entry_keeps(
    min_width: f32,
    max_widths: cranpose_ui_layout::BoundRange,
    stamp_fields: (u32, u32),
    layout: &crate::text::PreparedTextLayout,
    bounds: TextBounds,
    stamp: (u64, u32),
) -> bool {
    let (bound_min, bound_max) = bounds.widths;
    min_width.to_bits() == bound_min.to_bits()
        && entry_matches_stamp(stamp_fields.0, stamp_fields.1, stamp)
        && max_widths.contains(bound_max)
        && layout.fitted_in(bounds.max_height)
}

impl TextLayoutCache {
    #[inline]
    pub(super) fn latest_layout(&self) -> &Rc<crate::text::PreparedTextLayout> {
        match self {
            Self::One { layout, .. } => layout,
            Self::Many(entries) => &entries[0].layout,
            Self::Empty => unreachable!("prepared layout cache populated before read"),
        }
    }

    #[inline]
    pub(super) fn latest_keeps(&self, bounds: TextBounds, stamp: (u64, u32)) -> bool {
        match self {
            Self::Empty => false,
            Self::One {
                min_width,
                max_widths,
                text_generation,
                font_scale_fingerprint,
                layout,
            } => entry_keeps(
                *min_width,
                *max_widths,
                (*text_generation, *font_scale_fingerprint),
                layout,
                bounds,
                stamp,
            ),
            Self::Many(entries) => entries.first().is_some_and(|e| e.keeps(bounds, stamp)),
        }
    }

    pub(super) fn latest_for_stamp(
        &self,
        stamp: (u64, u32),
    ) -> Option<&Rc<crate::text::PreparedTextLayout>> {
        match self {
            Self::Empty => None,
            Self::One {
                text_generation,
                font_scale_fingerprint,
                layout,
                ..
            } => entry_matches_stamp(*text_generation, *font_scale_fingerprint, stamp)
                .then_some(layout),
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
            Self::One {
                min_width,
                max_widths,
                text_generation,
                font_scale_fingerprint,
                layout,
            } => entry_keeps(
                *min_width,
                *max_widths,
                (*text_generation, *font_scale_fingerprint),
                layout,
                bounds,
                stamp,
            )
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
            Self::One {
                min_width,
                max_widths,
                text_generation,
                font_scale_fingerprint,
                layout,
            } => {
                if entry_matches_stamp(*text_generation, *font_scale_fingerprint, stamp)
                    && layout.fitted_in(bounds.max_height)
                    && let Some(prepared) = Rc::get_mut(layout)
                    && prepared
                        .try_realign(widths, prepared.visual_style.paragraph_style.text_align)
                {
                    *min_width = widths.0;
                    *max_widths = prepared.max_widths_kept(widths.0);
                    return true;
                }
                entry_keeps(
                    *min_width,
                    *max_widths,
                    (*text_generation, *font_scale_fingerprint),
                    layout,
                    bounds,
                    stamp,
                )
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
                entries[..=index].rotate_right(1);
                true
            }
        }
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Empty => {}
            Self::One { .. } => *self = Self::Empty,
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

    pub(super) fn push_front(&mut self, entry: TextPreparedLayoutCacheEntry) {
        match std::mem::take(self) {
            Self::Empty => {
                *self = Self::One {
                    min_width: entry.min_width,
                    max_widths: entry.max_widths,
                    text_generation: entry.text_generation,
                    font_scale_fingerprint: entry.font_scale_fingerprint,
                    layout: entry.layout,
                };
            }
            Self::One {
                min_width,
                max_widths,
                text_generation,
                font_scale_fingerprint,
                layout,
            } => {
                let previous = TextPreparedLayoutCacheEntry {
                    min_width,
                    max_widths,
                    text_generation,
                    font_scale_fingerprint,
                    layout,
                };
                *self = Self::Many(vec![entry, previous]);
            }
            Self::Many(mut entries) => {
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
            Self::One { .. } => {
                let Self::One { layout, .. } = std::mem::take(self) else {
                    return;
                };
                context.text.retire(replaced, std::iter::once(layout));
            }
            Self::Many(entries) => {
                let layouts = entries.drain(..).map(|entry| entry.layout);
                context.text.retire(replaced, layouts);
            }
        }
    }
}
