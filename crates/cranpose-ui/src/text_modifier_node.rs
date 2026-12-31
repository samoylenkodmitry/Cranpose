use std::{cell::Cell, rc::Rc, sync::Arc};

use cranpose_foundation::{
    Constraints, DelegatableNode, DrawModifierNode, LayoutModifierNode, Measurable, ModifierNode,
    ModifierNodeContext, NodeCapabilities, NodeState, SemanticsConfiguration, SemanticsNode, Size,
    WeakNodeHandle,
};

use crate::{
    density::{Density, density_by_id},
    layout::modifier_chain_measure::{LeafHoldRequest, LeafMeasure, register_one_leaf_measure},
    text::{
        AnnotatedString, PreparedTextLayout, RenderString, SharedTextStyle, TextLayoutOptions,
        TextStyle, layout_cache::CacheAdmission,
    },
};

/// Node that stores text content and handles measurement, drawing, and semantics.
///
/// This node implements three capabilities:
/// - **Layout**: Measures text and returns appropriate size
/// - **Draw**: Supplies prepared text state consumed by scene building
/// - **Semantics**: Provides text content for accessibility
///
/// Matches Jetpack Compose: `TextStringSimpleNode` in
/// `compose/foundation/foundation/src/commonMain/kotlin/androidx/compose/foundation/text/modifiers/TextStringSimpleNode.kt`
pub struct TextModifierNode {
    text: Arc<RenderString>,
    style: SharedTextStyle,
    cache: Cell<TextLayoutCache>,
    self_handle: WeakNodeHandle<Self>,
    state: NodeState,
    density_and_flags: Cell<u16>,
    max_lines: u8,
    min_lines_and_wrap: u8,
}

const _: () = assert!(
    size_of::<TextModifierNode>() <= 48,
    "TextModifierNode stays at most 48 B"
);

impl std::fmt::Debug for TextModifierNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.with_cache(|cache| {
            f.debug_struct("TextModifierNode")
                .field("text", &self.text)
                .field("style", &self.style)
                .field("cache", cache)
                .field("state", &self.state)
                .field("max_lines", &self.max_lines)
                .finish()
        })
    }
}

#[path = "text_modifier_node/cache.rs"]
mod cache;
#[path = "text_modifier_node/element.rs"]
mod element;
#[path = "text_modifier_node/hold.rs"]
mod hold;
#[path = "text_modifier_node/intrinsics.rs"]
mod intrinsics;
#[path = "text_modifier_node/packed_state.rs"]
mod packed_state;
#[path = "text_modifier_node/slab.rs"]
mod slab;
#[path = "text_modifier_node/update.rs"]
mod update;
use cache::{
    CachedTextMeasure, HoldLookup, LayoutStamp, MeasuredEntry, StoreMode, TextBounds,
    TextLayoutCache,
};
pub use element::TextModifierElement;
pub(crate) use element::{RecentTextStyles, shared_text_style};
use packed_state::{
    DENSITY_ID_RARE, FLAG_CHANGED, FLAG_OVERFLOW_MASK, FLAG_OVERFLOW_SHIFT, MAX_LINES_RARE,
    MAX_LINES_UNBOUNDED, MIN_LINES_MASK, MIN_LINES_RARE, OVERFLOW_CLIP, OVERFLOW_ELLIPSIS,
    OVERFLOW_MIDDLE_ELLIPSIS, OVERFLOW_SCALE_DOWN, OVERFLOW_START_ELLIPSIS, OVERFLOW_VISIBLE,
    RareTextOptions, SOFT_WRAP_BIT, decode_admission, encode_density_id, encode_source_bits,
    pack_text_state,
};
pub(crate) use slab::{TextChunk, TextPreparedLayoutHandle, TextSlabHandle};
#[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
pub(crate) use slab::{TextNodeSlab, alloc_slab_text_node};

impl TextModifierNode {
    #[inline]
    fn with_cache<R>(&self, read: impl FnOnce(&TextLayoutCache) -> R) -> R {
        let cache = self.cache.take();
        let result = read(&cache);
        // `self.cache` holds default `Empty` (no heap ownership); forgetting it
        // avoids invoking `drop_in_place::<TextLayoutCache>` on every read.
        std::mem::forget(self.cache.replace(cache));
        result
    }

    #[inline]
    fn with_cache_mut<R>(&self, edit: impl FnOnce(&mut TextLayoutCache) -> R) -> R {
        let mut cache = self.cache.take();
        let result = edit(&mut cache);
        // `self.cache` holds default `Empty` (no heap ownership); forgetting it
        // avoids invoking `drop_in_place::<TextLayoutCache>` on every update.
        std::mem::forget(self.cache.replace(cache));
        result
    }

    #[inline]
    fn flags(&self) -> u8 {
        self.density_and_flags.get().to_le_bytes()[0]
    }

    #[inline]
    fn set_flags(&self, flags: u8) {
        let [_, density_id] = self.density_and_flags.get().to_le_bytes();
        self.density_and_flags
            .set(u16::from_le_bytes([flags, density_id]));
    }

    #[inline]
    fn density_id(&self) -> u8 {
        self.density_and_flags.get().to_le_bytes()[1]
    }

    #[inline]
    fn set_density_id(&self, density_id: u8) {
        let [flags, _] = self.density_and_flags.get().to_le_bytes();
        self.density_and_flags
            .set(u16::from_le_bytes([flags, density_id]));
    }

    #[inline]
    fn density(&self) -> Density {
        let id = self.density_id();
        if id == DENSITY_ID_RARE {
            self.with_cache(|cache| {
                cache
                    .rare()
                    .map_or_else(Density::default, |rare| rare.rare_density)
            })
        } else {
            density_by_id(u16::from(id))
        }
    }

    #[inline]
    fn density_px(&self) -> f32 {
        self.density().density()
    }

    #[inline]
    fn equals_annotated(&self, other: &AnnotatedString) -> bool {
        self.with_cache(|cache| match cache.handled_text() {
            Some(shown) => shown == other,
            None => {
                !other.has_clickable_links()
                    && (Arc::ptr_eq(&self.text, other.render_string())
                        || *self.text == **other.render_string())
            }
        })
    }

    #[inline]
    fn soft_wrap(&self) -> bool {
        (self.min_lines_and_wrap & SOFT_WRAP_BIT) != 0
    }

    #[inline]
    fn admission(&self) -> CacheAdmission {
        decode_admission(self.flags())
    }

    #[inline]
    fn is_scale_down(&self) -> bool {
        ((self.flags() & FLAG_OVERFLOW_MASK) >> FLAG_OVERFLOW_SHIFT) == OVERFLOW_SCALE_DOWN
    }

    #[inline]
    fn overflow_from_flags(flags: u8, rare: Option<&RareTextOptions>) -> crate::text::TextOverflow {
        if (flags & FLAG_OVERFLOW_MASK) == 0 {
            return crate::text::TextOverflow::Clip;
        }
        match (flags & FLAG_OVERFLOW_MASK) >> FLAG_OVERFLOW_SHIFT {
            OVERFLOW_CLIP => crate::text::TextOverflow::Clip,
            OVERFLOW_ELLIPSIS => crate::text::TextOverflow::Ellipsis,
            OVERFLOW_VISIBLE => crate::text::TextOverflow::Visible,
            OVERFLOW_START_ELLIPSIS => crate::text::TextOverflow::StartEllipsis,
            OVERFLOW_MIDDLE_ELLIPSIS => crate::text::TextOverflow::MiddleEllipsis,
            _ => crate::text::TextOverflow::ScaleDown {
                min_font_size_sp: rare.map_or(1.0, |rare| rare.scale_down_min_sp),
            },
        }
    }

    #[inline]
    fn overflow_with_rare(&self, rare: Option<&RareTextOptions>) -> crate::text::TextOverflow {
        Self::overflow_from_flags(self.flags(), rare)
    }

    #[inline]
    fn max_lines_with_rare(&self, rare: Option<&RareTextOptions>) -> usize {
        match self.max_lines {
            MAX_LINES_UNBOUNDED => usize::MAX,
            MAX_LINES_RARE => rare.map_or(usize::MAX, |rare| rare.max_lines as usize),
            inline => usize::from(inline),
        }
    }

    #[inline]
    fn min_lines_with_rare(&self, rare: Option<&RareTextOptions>) -> usize {
        let inline = self.min_lines_and_wrap & MIN_LINES_MASK;
        if inline == MIN_LINES_RARE {
            rare.map_or(1, |rare| usize::from(rare.min_lines))
        } else {
            usize::from(inline)
        }
    }

    #[inline]
    fn options_from_flags(&self, flags: u8, rare: Option<&RareTextOptions>) -> TextLayoutOptions {
        TextLayoutOptions {
            overflow: Self::overflow_from_flags(flags, rare),
            soft_wrap: self.soft_wrap(),
            max_lines: self.max_lines_with_rare(rare),
            min_lines: self.min_lines_with_rare(rare),
        }
    }

    #[inline]
    fn options_with_rare(&self, rare: Option<&RareTextOptions>) -> TextLayoutOptions {
        self.options_from_flags(self.flags(), rare)
    }

    #[inline]
    fn max_lines_value(&self) -> usize {
        if self.max_lines == MAX_LINES_RARE {
            self.with_cache(|cache| self.max_lines_with_rare(cache.rare()))
        } else {
            self.max_lines_with_rare(None)
        }
    }

    #[inline]
    fn min_lines_value(&self) -> usize {
        if (self.min_lines_and_wrap & MIN_LINES_MASK) == MIN_LINES_RARE {
            self.with_cache(|cache| self.min_lines_with_rare(cache.rare()))
        } else {
            self.min_lines_with_rare(None)
        }
    }

    #[inline]
    fn take_changed(&self) -> bool {
        let flags = self.flags();
        if (flags & FLAG_CHANGED) == 0 {
            return false;
        }
        self.set_flags(flags & !FLAG_CHANGED);
        true
    }

    fn same_options(&self, options: TextLayoutOptions) -> bool {
        self.options() == options.normalized()
    }

    // The frame the text is laid out in within `bounds`.
    fn frame_with_rare(
        &self,
        bounds: TextBounds,
        rare: Option<&RareTextOptions>,
    ) -> crate::text::text_frame::TextFrame {
        let (min_width, max_width) = bounds.widths;
        crate::text::text_frame::TextFrame {
            min_width,
            max_width,
            max_height: bounds.max_height,
            options: self.options_with_rare(rare),
        }
    }

    #[cold]
    #[inline(never)]
    fn materialize_compact(
        &self,
        body: &cranpose_text::TextLayoutBody,
        widths: (f32, f32),
        rare: Option<&RareTextOptions>,
    ) -> Rc<PreparedTextLayout> {
        Rc::new(PreparedTextLayout::from_compact(
            Arc::clone(&self.text),
            self.style.clone(),
            body,
            widths,
            self.options_with_rare(rare),
        ))
    }

    fn build_drawn_text(
        &self,
        entry: &MeasuredEntry<'_>,
        rare: Option<&RareTextOptions>,
        rect: cranpose_ui_graphics::Rect,
    ) -> crate::DrawnText {
        match entry {
            MeasuredEntry::Compact {
                flags,
                max_width,
                body,
            } => crate::DrawnText {
                rect,
                pan: None,
                text: Arc::clone(&self.text),
                visual_style: self.style.clone(),
                layout: cache::compact_to_layout(body, *flags, *max_width),
                overflow: self.overflow_with_rare(rare),
            },
            MeasuredEntry::Prepared(prepared) => {
                crate::DrawnText::from_prepared(rect, None, prepared)
            }
        }
    }

    #[inline]
    fn shared_text_with_rare<'a>(
        &'a self,
        rare: Option<&'a RareTextOptions>,
    ) -> crate::text::measure::SharedText<'a> {
        let content = rare
            .and_then(|rare| rare.annotated_with_handlers.as_ref())
            .map_or(
                crate::text::measure::SharedTextContent::Render(&self.text),
                crate::text::measure::SharedTextContent::Annotated,
            );
        crate::text::measure::SharedText {
            text: content,
            style: &self.style,
        }
    }

    #[inline]
    fn shared_text<'a>(
        &'a self,
        cache: &'a TextLayoutCache,
    ) -> crate::text::measure::SharedText<'a> {
        self.shared_text_with_rare(cache.rare())
    }

    // Lays the text out in `bounds`, returning its size, alignment lines, and
    // optional kept width range directly when the compact inline slot is
    // filled. Out of line: most asks find a layout held.
    #[inline(never)]
    fn lay_out(
        &self,
        context: Option<&crate::render_state::AppContext>,
        cache: &mut TextLayoutCache,
        flags: u8,
        bounds: TextBounds,
        now: LayoutStamp,
        mode: StoreMode,
    ) -> CachedTextMeasure {
        if let Some(slot) = cache.inline_slot(bounds, now) {
            let rare = cache.rare();
            let text = self.shared_text_with_rare(rare);
            let frame = crate::text::text_frame::TextFrame {
                min_width: bounds.widths.0,
                max_width: bounds.widths.1,
                max_height: bounds.max_height,
                options: self.options_from_flags(flags, rare),
            };
            let admission = decode_admission(flags);
            let prepared = match context {
                Some(ctx) => {
                    crate::text::measure::prepare_shared_compact_in(ctx, &text, frame, admission)
                }
                None => prepare_shared_compact_current(&text, frame, admission),
            };
            match prepared {
                crate::text::measure::PreparedLayout::Compact(body) => {
                    return cache.set_one_body(slot, bounds, body, mode);
                }
                crate::text::measure::PreparedLayout::Prepared(prepared) => {
                    cache.push_front_prepared(bounds.widths.0, now, prepared);
                }
            }
        } else {
            self.lay_out_many(cache, bounds, now);
        }
        Self::finish_many_lay_out(cache, bounds, now, mode)
    }

    #[cold]
    #[inline(never)]
    fn finish_many_lay_out(
        cache: &mut TextLayoutCache,
        bounds: TextBounds,
        now: LayoutStamp,
        mode: StoreMode,
    ) -> CachedTextMeasure {
        match mode {
            StoreMode::Unmeasured => CachedTextMeasure {
                size: cache.latest_size(now).unwrap_or_default(),
                alignment_lines: cranpose_ui_layout::AlignmentLines::default(),
                kept: hold::KeptMeasure::None,
            },
            StoreMode::Measured(lookup) => {
                let (size, alignment_lines) = cache.measure_latest();
                let kept = if lookup == HoldLookup::Find {
                    hold::kept_from_found(size, cache.find_kept(bounds, now))
                } else {
                    hold::KeptMeasure::None
                };
                CachedTextMeasure {
                    size,
                    alignment_lines,
                    kept,
                }
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn lay_out_many(&self, cache: &mut TextLayoutCache, bounds: TextBounds, now: LayoutStamp) {
        if let Some(inline) = cache.take_live_inline_body(now) {
            let layout = self.materialize_compact(&inline.body, inline.widths, cache.rare());
            cache.set_promoted_inline(inline, layout);
        }
        let spare = cache.pop_if_full();
        let layout = if let Some(latest) = cache.latest_held(bounds, now) {
            latest.at_widths(bounds.widths, self.style.paragraph_style.text_align, spare)
        } else {
            let rare = cache.rare();
            let text = self.shared_text(cache);
            crate::text::measure::prepare_shared(
                &text,
                self.frame_with_rare(bounds, rare),
                self.admission(),
                cache.latest_layout(now).map(|latest| &latest.layout),
            )
        };
        cache.push_front_prepared(bounds.widths.0, now, layout);
    }

    // The size of the layout the cache holds for `bounds` and the max widths
    // that keep it; `None` when the cache holds none.
    #[inline]
    fn cached_widths(&self, bounds: TextBounds) -> Option<(Size, cranpose_ui_layout::BoundRange)> {
        let now = LayoutStamp::now();
        self.with_cache(|cache| cache.find_kept(bounds, now))
    }

    #[inline]
    fn measure_cached_layout(
        &self,
        context: Option<&crate::render_state::AppContext>,
        flags: u8,
        bounds: TextBounds,
        lookup: HoldLookup,
    ) -> CachedTextMeasure {
        let now = context.map_or_else(LayoutStamp::now, LayoutStamp::of_context);
        self.with_cache_mut(|cache| {
            if !matches!(
                *cache,
                TextLayoutCache::Empty | TextLayoutCache::Unlaid { .. }
            ) && let Some(measured) =
                cache.measure_in_cached(bounds, now, self.style.paragraph_style.text_align, lookup)
            {
                return measured;
            }
            self.lay_out(
                context,
                cache,
                flags,
                bounds,
                now,
                StoreMode::Measured(lookup),
            )
        })
    }

    #[cold]
    #[inline(never)]
    fn density_px_rare(&self) -> f32 {
        self.density_px()
    }

    pub(crate) fn measure_text_node(
        &self,
        constraints: Constraints,
        hold: LeafHoldRequest,
        out_hold: &mut crate::widgets::nodes::MeasuredHold,
    ) -> LeafMeasure {
        self.measure_text_node_in(None, constraints, hold, out_hold)
    }

    pub(crate) fn measure_text_node_in(
        &self,
        context: Option<&crate::render_state::AppContext>,
        constraints: Constraints,
        hold: LeafHoldRequest,
        out_hold: &mut crate::widgets::nodes::MeasuredHold,
    ) -> LeafMeasure {
        let [mut flags, density_id] = self.density_and_flags.get().to_le_bytes();
        let lookup = match hold {
            LeafHoldRequest::Skip => HoldLookup::Skip,
            LeafHoldRequest::IfUnchanged | LeafHoldRequest::Compute => {
                let changed = (flags & FLAG_CHANGED) != 0;
                if changed {
                    flags &= !FLAG_CHANGED;
                    self.density_and_flags
                        .set(u16::from_le_bytes([flags, density_id]));
                }
                if changed && matches!(hold, LeafHoldRequest::IfUnchanged) {
                    HoldLookup::Skip
                } else {
                    HoldLookup::Find
                }
            }
        };
        let bounds = hold::bounds_from_flags(flags, constraints);
        let measured = self.measure_cached_layout(context, flags, bounds, lookup);
        let density_px = if density_id == DENSITY_ID_RARE {
            self.density_px_rare()
        } else {
            density_by_id(u16::from(density_id)).density()
        };
        hold::finish_text_measure(measured, constraints, bounds, density_px, out_hold)
    }

    // Returns the text drawn for `rect` without allocating an
    // `Rc<PreparedTextLayout>`.
    #[cfg_attr(not(target_arch = "wasm32"), inline)]
    pub(crate) fn drawn_text(&self, rect: cranpose_ui_graphics::Rect) -> Option<crate::DrawnText> {
        let now = LayoutStamp::now();
        let cache = self.cache.take();
        let result = if let TextLayoutCache::OneBody {
            flags,
            stamp,
            max_width,
            ref body,
        } = cache
            && (flags & cache::BODY_FLAG_MEASURED) != 0
            && now.matches_short(stamp)
        {
            Some(crate::DrawnText {
                rect,
                pan: None,
                text: Arc::clone(&self.text),
                visual_style: self.style.clone(),
                layout: cache::compact_to_layout(body, flags, max_width),
                overflow: self.overflow_with_rare(None),
            })
        } else {
            None
        };
        std::mem::forget(self.cache.replace(cache));
        result.or_else(|| self.drawn_text_slow(now, rect))
    }

    #[cold]
    #[inline(never)]
    fn drawn_text_slow(
        &self,
        now: LayoutStamp,
        rect: cranpose_ui_graphics::Rect,
    ) -> Option<crate::DrawnText> {
        self.with_cache_mut(|cache| {
            if let Some(entry) = cache.measured_entry(now) {
                return Some(self.build_drawn_text(&entry, cache.rare(), rect));
            }
            if !self.ensure_measured(cache, now) {
                return None;
            }
            let entry = cache.measured_entry(now)?;
            Some(self.build_drawn_text(&entry, cache.rare(), rect))
        })
    }

    #[inline(never)]
    fn ensure_measured(&self, cache: &mut TextLayoutCache, now: LayoutStamp) -> bool {
        let Some(bounds) = cache.measured_bounds() else {
            return false;
        };
        let align = self.style.paragraph_style.text_align;
        if cache
            .measure_in_cached(bounds, now, align, HoldLookup::Skip)
            .is_none()
        {
            let _: CachedTextMeasure = self.lay_out(
                None,
                cache,
                self.flags(),
                bounds,
                now,
                StoreMode::Measured(HoldLookup::Skip),
            );
        }
        true
    }

    fn take_or_promote_measured(
        &self,
        cache: &mut TextLayoutCache,
        now: LayoutStamp,
    ) -> Option<Rc<PreparedTextLayout>> {
        match cache.measured_entry(now)? {
            MeasuredEntry::Compact {
                flags,
                max_width,
                body,
            } => {
                let layout = self.materialize_compact(
                    body,
                    cache::compact_widths(flags, max_width),
                    cache.rare(),
                );
                cache.promote_measured_body(Rc::clone(&layout));
                Some(layout)
            }
            MeasuredEntry::Prepared(layout) => Some(Rc::clone(layout)),
        }
    }

    // The layout the node measured, whose size it takes; `None` before it
    // measures.
    pub(crate) fn measured_layout(&self) -> Option<Rc<PreparedTextLayout>> {
        let now = LayoutStamp::now();
        self.with_cache_mut(|cache| self.take_or_promote_measured(cache, now))
            .or_else(|| self.measured_anew(now))
    }

    // The layout of the text in the bounds the node measured in last, for a
    // text, fonts or a scale that changed since. Out of line: a frame measures
    // such a node before it draws it.
    #[inline(never)]
    fn measured_anew(&self, now: LayoutStamp) -> Option<Rc<PreparedTextLayout>> {
        self.with_cache_mut(|cache| {
            if !self.ensure_measured(cache, now) {
                return None;
            }
            self.take_or_promote_measured(cache, now)
        })
    }

    // Whether the node shows its text in `style` with `options` on
    // `density`'s grid.
    pub(crate) fn looks(
        &self,
        style: &SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) -> bool {
        self.style == *style && self.same_options(options) && self.density() == density
    }

    // Whether the node shows `text`.
    pub(crate) fn reads(&self, text: &crate::widgets::StaticText) -> bool {
        self.with_cache(|cache| text.is_shown(&self.text, cache.handled_text()))
    }

    /// A text node sized on `density`'s device pixel grid.
    pub fn new(
        text: AnnotatedString,
        style: impl Into<SharedTextStyle>,
        options: TextLayoutOptions,
        density: Density,
    ) -> Self {
        Self::with_self_handle(text, style.into(), options, density, WeakNodeHandle::new())
    }

    pub(crate) fn with_self_handle(
        text: AnnotatedString,
        style: SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
        self_handle: WeakNodeHandle<Self>,
    ) -> Self {
        register_one_leaf_measure(measure_text_node_leaf);
        let packed = pack_text_state(text, options.normalized(), density);
        let initial_flags = encode_source_bits(CacheAdmission::First, packed.overflow_kind);
        Self {
            text: packed.content,
            style,
            cache: Cell::new(TextLayoutCache::from_rare(packed.rare)),
            self_handle,
            state: NodeState::new(),
            density_and_flags: Cell::new(u16::from_le_bytes([initial_flags, packed.density_id])),
            max_lines: packed.max_lines,
            min_lines_and_wrap: packed.min_lines_and_wrap,
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(super) fn init_in_empty_slot(
        &mut self,
        text: AnnotatedString,
        style: SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) {
        register_one_leaf_measure(measure_text_node_leaf);
        let packed = pack_text_state(text, options.normalized(), density);
        let initial_flags = encode_source_bits(CacheAdmission::First, packed.overflow_kind);
        self.text = packed.content;
        self.style = style;
        if let Some(rare) = packed.rare {
            self.cache.set(TextLayoutCache::from_rare(Some(rare)));
        }
        self.density_and_flags
            .set(u16::from_le_bytes([initial_flags, packed.density_id]));
        self.max_lines = packed.max_lines;
        self.min_lines_and_wrap = packed.min_lines_and_wrap;
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(super) fn reset_to_empty(
        &mut self,
        empty_text: &Arc<RenderString>,
        empty_style: &SharedTextStyle,
    ) {
        if !Arc::ptr_eq(&self.text, empty_text) {
            self.text = Arc::clone(empty_text);
        }
        self.style = empty_style.clone();
        self.cache.set(TextLayoutCache::default());
        self.self_handle = WeakNodeHandle::new();
        self.state = NodeState::new();
        self.density_and_flags.set(0);
        self.max_lines = MAX_LINES_UNBOUNDED;
        self.min_lines_and_wrap = SOFT_WRAP_BIT;
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(super) fn empty_slot(text: &Arc<RenderString>, style: &SharedTextStyle) -> Self {
        Self {
            text: Arc::clone(text),
            style: style.clone(),
            cache: Cell::new(TextLayoutCache::default()),
            self_handle: WeakNodeHandle::new(),
            state: NodeState::new(),
            density_and_flags: Cell::new(0),
            max_lines: MAX_LINES_UNBOUNDED,
            min_lines_and_wrap: SOFT_WRAP_BIT,
        }
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[inline]
    pub(super) fn set_self_handle(&mut self, handle: WeakNodeHandle<Self>) {
        self.self_handle = handle;
    }

    #[cfg(not(any(target_arch = "wasm32", target_os = "espidf")))]
    #[cold]
    #[inline(never)]
    pub(super) fn snapshot_clone(&self) -> Self {
        Self::with_self_handle(
            self.annotated_text(),
            self.style.clone(),
            self.options(),
            self.density(),
            WeakNodeHandle::new(),
        )
    }

    #[inline]
    pub(crate) fn layout_handle(&self) -> Option<TextPreparedLayoutHandle> {
        self.self_handle
            .upgrade()
            .map(TextPreparedLayoutHandle::from_handle)
    }

    // The text's size rounded up to whole device pixels, as Compose sizes a
    // text node (`TextLayoutResult.size` is the paragraph's size, `ceil`ed),
    // so whatever follows it starts on the pixel grid.
    #[inline]
    fn pixel_size(&self, size: Size) -> Size {
        let density_px = self.density_px();
        Size {
            width: cranpose_ui_layout::ceil_to_grid(size.width, density_px),
            height: cranpose_ui_layout::ceil_to_grid(size.height, density_px),
        }
    }

    // The bounds the text lays out in under `constraints`: Compose's
    // `finalConstraints` read the min and the max width, and a text that
    // scales down fits the max height.
    fn bounds(&self, constraints: Constraints) -> TextBounds {
        hold::bounds_from_flags(self.flags(), constraints)
    }

    /// Returns the plain text of the node.
    pub fn text(&self) -> &str {
        self.text.text()
    }

    /// Returns the node's text with its span styles and annotations.
    pub fn annotated_text(&self) -> AnnotatedString {
        self.with_cache(|cache| cache.handled_text().cloned())
            .unwrap_or_else(|| AnnotatedString::from(Arc::clone(&self.text)))
    }

    /// Returns the style the text lays out with.
    pub fn style(&self) -> &TextStyle {
        &self.style
    }

    /// Returns the layout options: overflow, soft wrap, and minimum and maximum lines.
    pub fn options(&self) -> TextLayoutOptions {
        if self.is_scale_down()
            || self.max_lines == MAX_LINES_RARE
            || (self.min_lines_and_wrap & MIN_LINES_MASK) == MIN_LINES_RARE
        {
            self.with_cache(|cache| self.options_with_rare(cache.rare()))
        } else {
            self.options_with_rare(None)
        }
    }
}

impl Drop for TextModifierNode {
    fn drop(&mut self) {
        if self.cache.get_mut().has_cached_compact_body()
            && Arc::strong_count(&self.text) <= 2
            && self.text.is_plain_text()
        {
            self.retire_text_on_drop();
        }
    }
}

impl DelegatableNode for TextModifierNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for TextModifierNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        context.invalidate_capabilities(
            NodeCapabilities::LAYOUT | NodeCapabilities::DRAW | NodeCapabilities::SEMANTICS,
        );
    }

    fn as_draw_node(&self) -> Option<&dyn DrawModifierNode> {
        Some(self)
    }

    fn as_draw_node_mut(&mut self) -> Option<&mut dyn DrawModifierNode> {
        Some(self)
    }

    fn as_semantics_node(&self) -> Option<&dyn SemanticsNode> {
        Some(self)
    }

    fn as_semantics_node_mut(&mut self) -> Option<&mut dyn SemanticsNode> {
        Some(self)
    }

    fn as_layout_node(&self) -> Option<&dyn LayoutModifierNode> {
        Some(self)
    }

    fn as_layout_node_mut(&mut self) -> Option<&mut dyn LayoutModifierNode> {
        Some(self)
    }
}

impl LayoutModifierNode for TextModifierNode {
    // A text holds while its layout does and the bounds keep its size: it
    // measures nothing it wraps.
    fn measure_hold(
        &self,
        _density: f32,
        constraints: Constraints,
        size: Size,
        _wrapped: cranpose_ui_layout::WrappedHold,
    ) -> Option<cranpose_ui_layout::ConstraintsHold> {
        // A text changed in place since its last hold, as a ticker's is,
        // measures again next frame whatever the hold.
        if self.take_changed() {
            return None;
        }
        let bounds = self.bounds(constraints);
        let kept = self.cached_widths(bounds)?;
        hold::text_measured_hold_general(constraints, bounds, size, kept, self.density_px())
            .to_constraints_hold(constraints, size)
    }

    fn measure(
        &self,
        _context: &mut dyn ModifierNodeContext,
        _measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        let mut hold = crate::widgets::nodes::MeasuredHold::None;
        let measured = self.measure_text_node(constraints, LeafHoldRequest::Skip, &mut hold);

        cranpose_ui_layout::LayoutModifierMeasureResult::with_size(measured.size)
            .with_alignment_lines(measured.alignment_lines)
    }

    fn min_intrinsic_width(
        &self,
        _measurable: &dyn Measurable,
        _height: f32,
        _density: f32,
    ) -> f32 {
        cranpose_ui_layout::ceil_to_grid(self.min_intrinsic_text_width(), self.density_px())
    }

    fn max_intrinsic_width(
        &self,
        _measurable: &dyn Measurable,
        _height: f32,
        _density: f32,
    ) -> f32 {
        self.pixel_size(self.measure_text_content((0.0, f32::INFINITY)))
            .width
    }

    fn min_intrinsic_height(&self, _measurable: &dyn Measurable, width: f32, _density: f32) -> f32 {
        self.intrinsic_height(width)
    }

    fn max_intrinsic_height(&self, _measurable: &dyn Measurable, width: f32, _density: f32) -> f32 {
        self.intrinsic_height(width)
    }

    fn intrinsic_range(
        &self,
        _measurable: &dyn Measurable,
        kind: cranpose_ui_layout::IntrinsicKind,
        _density: f32,
    ) -> cranpose_ui_layout::HeldIntrinsic {
        self.intrinsic_size_range(kind)
    }
}

#[cold]
#[inline(never)]
fn prepare_shared_compact_current(
    text: &crate::text::measure::SharedText<'_>,
    frame: crate::text::text_frame::TextFrame,
    admission: CacheAdmission,
) -> crate::text::measure::PreparedLayout {
    let context = crate::render_state::require_current_app_context("text service access");
    crate::text::measure::prepare_shared_compact_in(&context, text, frame, admission)
}

fn measure_text_node_leaf(
    node: &dyn ModifierNode,
    constraints: Constraints,
    hold: LeafHoldRequest,
    out_hold: &mut crate::widgets::nodes::MeasuredHold,
) -> Option<LeafMeasure> {
    node.as_any()
        .downcast_ref::<TextModifierNode>()
        .map(|text| text.measure_text_node(constraints, hold, out_hold))
}

impl DrawModifierNode for TextModifierNode {}

impl SemanticsNode for TextModifierNode {
    fn merge_semantics(&self, config: &mut SemanticsConfiguration) {
        config
            .content_description
            .get_or_insert_with(|| self.text().to_string());
    }

    fn reach(&self) -> cranpose_foundation::SemanticsReach {
        cranpose_foundation::SemanticsReach::default()
    }
}

#[cfg(test)]
#[path = "tests/text_modifier_node_tests.rs"]
mod tests;
