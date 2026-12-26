use std::{
    cell::{Cell, Ref},
    rc::Rc,
    sync::Arc,
};

use cranpose_foundation::{
    Constraints, DelegatableNode, DrawModifierNode, LayoutModifierNode, Measurable, ModifierNode,
    ModifierNodeContext, NodeCapabilities, NodeHandle, NodeState, SemanticsConfiguration,
    SemanticsNode, Size, WeakNodeHandle,
};

use crate::{
    density::{Density, density_by_id},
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
#[path = "text_modifier_node/packed_state.rs"]
mod packed_state;
use cache::{LayoutStamp, MeasuredEntry, TextBounds, TextLayoutCache};
pub use element::TextModifierElement;
pub(crate) use element::{RecentTextStyles, shared_text_style};
use packed_state::{
    DENSITY_ID_RARE, FLAG_CHANGED, FLAG_OVERFLOW_MASK, FLAG_OVERFLOW_SHIFT, MAX_LINES_RARE,
    MAX_LINES_UNBOUNDED, MIN_LINES_MASK, MIN_LINES_RARE, OVERFLOW_CLIP, OVERFLOW_ELLIPSIS,
    OVERFLOW_MIDDLE_ELLIPSIS, OVERFLOW_SCALE_DOWN, OVERFLOW_START_ELLIPSIS, OVERFLOW_VISIBLE,
    RareTextOptions, SOFT_WRAP_BIT, decode_admission, encode_density_id, encode_source_bits,
    pack_text_state,
};

#[derive(Clone)]
pub(crate) struct TextPreparedLayoutHandle {
    node: NodeHandle<TextModifierNode>,
}

const _: () = assert!(
    size_of::<TextPreparedLayoutHandle>() <= 8,
    "TextPreparedLayoutHandle stays a thin 8 B handle"
);

impl std::fmt::Debug for TextPreparedLayoutHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextPreparedLayoutHandle")
            .field("node", &*self.borrow_node())
            .finish()
    }
}

impl TextPreparedLayoutHandle {
    pub(crate) fn from_handle(node: NodeHandle<TextModifierNode>) -> Self {
        Self { node }
    }

    #[inline]
    fn borrow_node(&self) -> Ref<'_, TextModifierNode> {
        self.node.borrow()
    }

    pub(crate) fn text_str(&self) -> Ref<'_, str> {
        Ref::map(self.borrow_node(), |node| node.text.text())
    }

    pub(crate) fn annotated_text(&self) -> AnnotatedString {
        self.borrow_node().annotated_text()
    }

    pub(crate) fn style(&self) -> Ref<'_, TextStyle> {
        Ref::map(self.borrow_node(), |node| &*node.style)
    }

    pub(crate) fn options(&self) -> TextLayoutOptions {
        self.borrow_node().options()
    }

    pub(crate) fn measured_layout(&self) -> Option<Rc<PreparedTextLayout>> {
        self.borrow_node().measured_layout()
    }

    pub(crate) fn drawn_text(&self, rect: cranpose_ui_graphics::Rect) -> Option<crate::DrawnText> {
        self.borrow_node().drawn_text(rect)
    }
}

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
    fn overflow_with_rare(&self, rare: Option<&RareTextOptions>) -> crate::text::TextOverflow {
        match (self.flags() & FLAG_OVERFLOW_MASK) >> FLAG_OVERFLOW_SHIFT {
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
    fn options_with_rare(&self, rare: Option<&RareTextOptions>) -> TextLayoutOptions {
        TextLayoutOptions {
            overflow: self.overflow_with_rare(rare),
            soft_wrap: self.soft_wrap(),
            max_lines: self.max_lines_with_rare(rare),
            min_lines: self.min_lines_with_rare(rare),
        }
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

    // Lays the text out from `text`, `style` and normalized `options` from
    // now on, dropping the layouts prepared from the old ones. The node
    // takes the element's style even when it equals the current one, so
    // the element, the node and the layouts prepared next share one
    // copy; the old one leaves with the layouts that hold it.
    fn update_source(
        &mut self,
        text: AnnotatedString,
        style: &SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) {
        let normalized = options.normalized();
        let shared_style = self.style.ptr_eq(style);
        let same_style = shared_style || *self.style == **style;
        if self.equals_annotated(&text) && same_style && self.options() == normalized {
            if self.density() != density {
                self.update_density(density);
            }
            return;
        }
        if !shared_style {
            self.style = style.clone();
        }
        self.replace_text(text, normalized, density);
    }

    // Out of line in a page: most elements give a text what it shows already.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn replace_text(
        &mut self,
        text: AnnotatedString,
        options: TextLayoutOptions,
        density: Density,
    ) {
        let packed = pack_text_state(text, options, density);
        let replaced = self.annotated_text();
        self.text = packed.content;
        self.max_lines = packed.max_lines;
        self.min_lines_and_wrap = packed.min_lines_and_wrap;
        let next_flags =
            FLAG_CHANGED | encode_source_bits(CacheAdmission::Changed, packed.overflow_kind);
        self.density_and_flags
            .set(u16::from_le_bytes([next_flags, packed.density_id]));
        self.retire_layouts(replaced);
        self.cache.get_mut().replace_rare(packed.rare);
    }

    fn update_density(&mut self, density: Density) {
        let (density_id, is_rare) = encode_density_id(density);
        let max_lines = u32::try_from(self.max_lines_value()).unwrap_or(u32::MAX);
        let min_lines = u16::try_from(self.min_lines_value()).unwrap_or(u16::MAX);
        self.set_density_id(density_id);
        let cache = self.cache.get_mut();
        if let Some(rare) = cache.rare_mut() {
            rare.rare_density = density;
        } else if is_rare {
            cache.replace_rare(Some(Box::new(RareTextOptions {
                scale_down_min_sp: 1.0,
                max_lines,
                min_lines,
                rare_density: density,
                annotated_with_handlers: None,
            })));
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
    fn shared_text<'a>(
        &'a self,
        cache: &'a TextLayoutCache,
    ) -> crate::text::measure::SharedText<'a> {
        let content = cache.handled_text().map_or(
            crate::text::measure::SharedTextContent::Render(&self.text),
            crate::text::measure::SharedTextContent::Annotated,
        );
        crate::text::measure::SharedText {
            text: content,
            style: &self.style,
        }
    }

    // Lays the text out in `bounds`, whose layout the cache holds first then:
    // inline in `OneBody` when a single compact body suffices, else promoted
    // into `Many`. Out of line: most asks find a layout held.
    #[inline(never)]
    fn lay_out(&self, cache: &mut TextLayoutCache, bounds: TextBounds, now: LayoutStamp) {
        if let Some(slot) = cache.inline_slot(bounds, now) {
            let rare = cache.rare();
            let text = self.shared_text(cache);
            match crate::text::measure::prepare_shared_compact(
                &text,
                self.frame_with_rare(bounds, rare),
                self.admission(),
            ) {
                crate::text::measure::PreparedLayout::Compact(body) => {
                    cache.set_one_body(slot, bounds.widths.1, body);
                }
                crate::text::measure::PreparedLayout::Prepared(prepared) => {
                    cache.push_front_prepared(bounds.widths.0, now, prepared);
                }
            }
            return;
        }
        self.lay_out_many(cache, bounds, now);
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

    // The widest word of the text: see `crate::text::measure::min_intrinsic_text_width`.
    fn min_intrinsic_text_width(&self) -> f32 {
        let annotated = self.annotated_text();
        crate::text::measure::min_intrinsic_text_width(&annotated, &self.style)
    }

    fn measure_layout(&self, bounds: TextBounds) -> (Size, cranpose_ui_layout::AlignmentLines) {
        let now = LayoutStamp::now();
        let align = self.style.paragraph_style.text_align;
        self.with_cache_mut(|cache| {
            if let Some(measured) = cache.measure_in(bounds, now, align) {
                return measured;
            }
            self.lay_out(cache, bounds, now);
            cache.measure_latest()
        })
    }

    // Returns the text drawn for `rect` without allocating an
    // `Rc<PreparedTextLayout>`. A board holds one copy of it: its code runs from
    // flash, and each copy takes 5 KB there.
    #[cfg_attr(target_os = "espidf", inline(never))]
    #[cfg_attr(not(any(target_arch = "wasm32", target_os = "espidf")), inline)]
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
        if cache.measure_in(bounds, now, align).is_none() {
            self.lay_out(cache, bounds, now);
            cache.mark_latest_measured();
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

    #[cold]
    #[inline(never)]
    fn retire_text_on_drop(&mut self) {
        let Some(context) = crate::render_state::current_app_context() else {
            return;
        };
        let replaced = std::mem::replace(
            &mut self.text,
            Arc::clone(AnnotatedString::default().render_string()),
        );
        context
            .text
            .try_retire_text(AnnotatedString::from(replaced));
    }

    // The layout the node measured, whose size it takes; `None` before it
    // measures.
    fn measured_layout(&self) -> Option<Rc<PreparedTextLayout>> {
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

    // Shows `text`, which differs from what the node shows, in `style`, equal
    // to its own, and as the node showed the other: what a ticker asks for
    // each frame.
    pub(crate) fn show_text(&mut self, text: AnnotatedString, style: &SharedTextStyle) {
        if !self.style.ptr_eq(style) {
            self.style = style.clone();
        }
        // The handlers of a text's links stand among the rare options.
        if text.has_clickable_links() || self.cache.get_mut().handled_text().is_some() {
            self.replace_text(text, self.options(), self.density());
            return;
        }
        let replaced = std::mem::replace(&mut self.text, text.into_render_string());
        let overflow = self.flags() & FLAG_OVERFLOW_MASK;
        self.set_flags(FLAG_CHANGED | overflow | encode_source_bits(CacheAdmission::Changed, 0));
        self.retire_layouts(AnnotatedString::from(replaced));
    }

    // Lets go of the layouts of `replaced`, which the node shows no more.
    fn retire_layouts(&mut self, replaced: AnnotatedString) {
        let context = crate::render_state::current_app_context();
        self.cache.get_mut().retire(replaced, context.as_deref());
    }

    // Shows `text` in `style` with `options` on `density`'s grid in place
    // of what the node showed, as an equal element's update does.
    pub(crate) fn show(
        &mut self,
        text: AnnotatedString,
        style: &SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) {
        self.update_source(text, style, options, density);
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

    fn with_self_handle(
        text: AnnotatedString,
        style: SharedTextStyle,
        options: TextLayoutOptions,
        density: Density,
        self_handle: WeakNodeHandle<Self>,
    ) -> Self {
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

    #[inline]
    pub(crate) fn layout_handle(&self) -> Option<TextPreparedLayoutHandle> {
        self.self_handle
            .upgrade()
            .map(TextPreparedLayoutHandle::from_handle)
    }

    /// The text's size rounded up to whole device pixels, as Compose sizes a
    /// text node (`TextLayoutResult.size` is the paragraph's size, `ceil`ed),
    /// so whatever follows it starts on the pixel grid.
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
        let max_height = if self.is_scale_down()
            && constraints.max_height.is_finite()
            && constraints.max_height > 0.0
        {
            constraints.max_height
        } else {
            f32::INFINITY
        };
        TextBounds {
            widths: (constraints.min_width.max(0.0), constraints.max_width),
            max_height,
        }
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

    fn measure_text_content(&self, widths: (f32, f32)) -> Size {
        let (bounds, now) = (TextBounds::between(widths), LayoutStamp::now());
        self.with_cache_mut(|cache| {
            if let Some(size) = cache.size_in(bounds, now) {
                return size;
            }
            self.lay_out(cache, bounds, now);
            cache.latest_size(now).unwrap_or_default()
        })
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
    /// A text holds while its layout does and the bounds keep its size: it
    /// measures nothing it wraps.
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
        let (text_size, max_widths) = self.cached_widths(bounds)?;
        // Constraints that neither end the measured size cut leave the text
        // its own; at an end of theirs the size may be cut.
        let density_px = self.density_px();
        let own = |size: f32, text: f32, (min, max): (f32, f32)| {
            (min < size && size < max)
                || size.to_bits() == cranpose_ui_layout::ceil_to_grid(text, density_px).to_bits()
        };
        if !own(size.width, text_size.width, bounds.widths)
            || !own(
                size.height,
                text_size.height,
                (constraints.min_height, constraints.max_height),
            )
        {
            return None;
        }
        let mut height = cranpose_ui_layout::AxisHold::sized(size.height);
        // A text that scales down fits the max height it was given.
        if bounds.max_height.is_finite() {
            height.max = height
                .max
                .intersect(cranpose_ui_layout::BoundRange::exactly(bounds.max_height))?;
        }
        Some(cranpose_ui_layout::ConstraintsHold {
            width: cranpose_ui_layout::AxisHold {
                min: cranpose_ui_layout::BoundRange::exactly(constraints.min_width),
                max: cranpose_ui_layout::BoundRange::from(size.width).intersect(max_widths)?,
            },
            height,
        })
    }

    fn measure(
        &self,
        _context: &mut dyn ModifierNodeContext,
        _measurable: &dyn Measurable,
        constraints: Constraints,
    ) -> cranpose_ui_layout::LayoutModifierMeasureResult {
        let (text_size, alignment_lines) = self.measure_layout(self.bounds(constraints));
        let density_px = self.density_px();
        // A length at the max or past it stays there however it rounds up.
        let fit = |text: f32, min: f32, max: f32| {
            if text >= max {
                max
            } else {
                cranpose_ui_layout::ceil_to_grid(text, density_px).clamp(min, max)
            }
        };
        let size = Size {
            width: fit(
                text_size.width,
                constraints.min_width,
                constraints.max_width,
            ),
            height: fit(
                text_size.height,
                constraints.min_height,
                constraints.max_height,
            ),
        };

        cranpose_ui_layout::LayoutModifierMeasureResult::with_size(size)
            .with_alignment_lines(alignment_lines)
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
        self.pixel_size(self.measure_text_content((0.0, intrinsic_width(width))))
            .height
    }

    fn max_intrinsic_height(&self, _measurable: &dyn Measurable, width: f32, _density: f32) -> f32 {
        self.pixel_size(self.measure_text_content((0.0, intrinsic_width(width))))
            .height
    }
}

// The max width an intrinsic height is asked at; a width that is not positive
// and finite is no limit.
fn intrinsic_width(width: f32) -> f32 {
    if width.is_finite() && width > 0.0 {
        width
    } else {
        f32::INFINITY
    }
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
