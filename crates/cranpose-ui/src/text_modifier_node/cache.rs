use std::rc::Rc;

use smallvec::{SmallVec, smallvec};

use super::RareTextOptions;
use crate::{
    modifier::Size,
    text::{AnnotatedString, PreparedTextLayout},
};

// The fonts and the display scale a layout was laid out with: the low halves
// of the text service's generation and of the scale's fingerprint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct LayoutStamp(u32);

impl LayoutStamp {
    // Those in force now.
    #[inline]
    pub(super) fn now() -> Self {
        let (text_generation, font_scale_fingerprint) = crate::render_state::text_layout_stamp();
        let gen16 = (text_generation & 0xffff) as u32;
        let fp16 = (font_scale_fingerprint ^ (font_scale_fingerprint >> 16)) & 0xffff;
        Self(gen16 | (fp16 << 16))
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

// One of the layouts of a text that keeps several.
#[derive(Debug)]
pub(super) struct KeptLayout {
    min_width: f32,
    stamp: LayoutStamp,
    layout: Rc<PreparedTextLayout>,
}

impl KeptLayout {
    // `kept_widths` while the layout stands for the fonts and scale of `now`.
    fn kept_widths(
        &self,
        bounds: TextBounds,
        now: LayoutStamp,
    ) -> Option<cranpose_ui_layout::BoundRange> {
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
    fn retire(&mut self) -> impl Iterator<Item = Rc<PreparedTextLayout>> {
        if let Some(bounds) = self.measured_bounds() {
            self.measured = Measured::Replaced {
                widths: bounds.widths,
            };
        }
        self.layouts.drain(..).map(|kept| kept.layout)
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
    One {
        stamp: LayoutStamp,
        fixed_width: bool,
        // Whether the node takes the size of this layout.
        measured: bool,
        layout: Rc<PreparedTextLayout>,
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

// The min width of the one layout a cache holds inline.
#[inline]
fn inline_min_width(fixed_width: bool, layout: &PreparedTextLayout) -> f32 {
    if fixed_width { layout.max_width() } else { 0.0 }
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
    // and the scale of `stamp`.
    #[inline]
    pub(super) fn measured_layout(&self, now: LayoutStamp) -> Option<&Rc<PreparedTextLayout>> {
        match self.cache_part() {
            Self::One {
                stamp,
                measured: true,
                layout,
                ..
            } if *stamp == now => Some(layout),
            Self::Many(kept) => kept
                .measured()
                .filter(|kept| kept.stamp == now)
                .map(|kept| &kept.layout),
            _ => None,
        }
    }

    // What the node measured its text in last; `None` when it never did.
    pub(super) fn measured_bounds(&self) -> Option<TextBounds> {
        match self.cache_part() {
            Self::Unlaid { widths } => Some(TextBounds::between(*widths)),
            Self::One {
                fixed_width,
                measured: true,
                layout,
                ..
            } => Some(TextBounds::of(
                layout,
                inline_min_width(*fixed_width, layout),
            )),
            Self::Many(kept) => kept.measured_bounds(),
            _ => None,
        }
    }

    // The layout asked for last.
    pub(super) fn latest(&self, now: LayoutStamp) -> Option<&Rc<PreparedTextLayout>> {
        match self.cache_part() {
            Self::One { stamp, layout, .. } => (*stamp == now).then_some(layout),
            Self::Many(kept) => kept
                .layouts
                .first()
                .filter(|latest| latest.stamp == now)
                .map(|latest| &latest.layout),
            _ => None,
        }
    }

    // The latest layout, when it breaks into the same lines in `bounds`.
    pub(super) fn latest_held(
        &self,
        bounds: TextBounds,
        now: LayoutStamp,
    ) -> Option<&Rc<PreparedTextLayout>> {
        self.latest(now).filter(|layout| bounds.held_by(layout))
    }

    // The size the text takes in `bounds`, of a layout that breaks into the
    // same lines there; `None` when the cache holds none.
    pub(super) fn size_in(&self, bounds: TextBounds, now: LayoutStamp) -> Option<Size> {
        let held = match self.cache_part() {
            Self::Many(kept) => kept
                .layouts
                .iter()
                .find(|kept| kept.stamp == now && bounds.held_by(&kept.layout))
                .map(|kept| &kept.layout),
            _ => self.latest_held(bounds, now),
        };
        held.map(|layout| layout.size_between(bounds.widths))
    }

    // The size of the layout held for `bounds` and the max widths that keep
    // it; `None` when the cache holds none.
    pub(super) fn find_kept(
        &self,
        bounds: TextBounds,
        now: LayoutStamp,
    ) -> Option<(Size, cranpose_ui_layout::BoundRange)> {
        match self.cache_part() {
            Self::One {
                stamp,
                fixed_width,
                layout,
                ..
            } if *stamp == now => {
                let min_width = inline_min_width(*fixed_width, layout);
                Some((layout.size(), kept_widths(layout, min_width, bounds)?))
            }
            Self::Many(kept) => kept
                .layouts
                .iter()
                .find_map(|kept| Some((kept.layout.size(), kept.kept_widths(bounds, now)?))),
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
    ) -> Option<&Rc<PreparedTextLayout>> {
        match self.cache_part_mut() {
            Self::One {
                stamp,
                fixed_width,
                measured,
                layout,
            } => {
                if *stamp != now {
                    return None;
                }
                let held = match inline_kind(bounds.widths) {
                    Some(fixed) if realign(layout, bounds) => {
                        *fixed_width = fixed;
                        true
                    }
                    _ => {
                        let min_width = inline_min_width(*fixed_width, layout);
                        kept_widths(layout, min_width, bounds).is_some()
                    }
                };
                *measured |= held;
                held.then_some(layout)
            }
            Self::Many(kept) => kept.measure_in(bounds, now),
            _ => None,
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
            let layouts = kept.retire();
            if let Some(context) = context {
                context.text.retire(replaced, layouts);
            }
            return;
        }
        let unlaid = part
            .measured_bounds()
            .map_or(Self::Empty, |bounds| Self::Unlaid {
                widths: bounds.widths,
            });
        let layout = match std::mem::replace(part, unlaid) {
            Self::One { layout, .. } => Some(layout),
            _ => None,
        };
        if let Some(context) = context {
            context.text.retire(replaced, layout);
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

    // Holds `layout` first, laid out from `min_width`, beside the others.
    pub(super) fn push_front(
        &mut self,
        min_width: f32,
        now: LayoutStamp,
        layout: Rc<PreparedTextLayout>,
    ) {
        let target = self.cache_part_mut();
        let newest = |layout| KeptLayout {
            min_width,
            stamp: now,
            layout,
        };
        *target = match std::mem::take(target) {
            Self::Many(mut kept) => {
                kept.push(newest(layout));
                Self::Many(kept)
            }
            Self::One {
                stamp,
                fixed_width,
                measured,
                layout: previous,
            } => {
                let previous = KeptLayout {
                    min_width: inline_min_width(fixed_width, &previous),
                    stamp,
                    layout: previous,
                };
                Self::Many(Box::new(KeptLayouts {
                    layouts: smallvec![newest(layout), previous],
                    measured: if measured {
                        Measured::Kept(1)
                    } else {
                        Measured::Nothing
                    },
                }))
            }
            _ => match inline_kind((min_width, layout.max_width())) {
                Some(fixed_width) => Self::One {
                    stamp: now,
                    fixed_width,
                    measured: false,
                    layout,
                },
                None => Self::Many(Box::new(KeptLayouts {
                    layouts: smallvec![newest(layout)],
                    measured: Measured::Nothing,
                })),
            },
        };
    }

    // Takes the layout held first as the one whose size the node takes.
    pub(super) fn measure_latest(&mut self) -> &Rc<PreparedTextLayout> {
        match self.cache_part_mut() {
            Self::One {
                measured, layout, ..
            } => {
                *measured = true;
                layout
            }
            Self::Many(kept) => kept.measure_newest(),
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
