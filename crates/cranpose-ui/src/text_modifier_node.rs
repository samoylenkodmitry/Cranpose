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
        AnnotatedString, RenderString, TextLayoutOptions, TextStyle, layout_cache::CacheAdmission,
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
    style: Arc<TextStyle>,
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

impl Drop for TextModifierNode {
    fn drop(&mut self) {
        if (self.flags() & FLAG_MEASURED_WIDTHS_IN_TABLE) != 0 {
            let key = self.table_key();
            let _: Option<()> = crate::thread_state::try_with(|state| {
                if let Ok(mut map) = state.rare_text_measured_widths.try_borrow_mut() {
                    map.remove(&key);
                }
            });
        }
    }
}

#[path = "text_modifier_node/cache.rs"]
mod cache;
#[path = "text_modifier_node/element.rs"]
mod element;
#[path = "text_modifier_node/packed_state.rs"]
mod packed_state;
use cache::{TextBounds, TextLayoutCache};
pub use element::TextModifierElement;
pub(crate) use element::{RecentTextStyles, shared_text_style, style_render_hash};
use packed_state::{
    DENSITY_ID_RARE, FLAG_CHANGED, FLAG_HAS_MEASURED_BOUNDS, FLAG_MEASURED_WIDTHS_IN_TABLE,
    FLAG_OVERFLOW_MASK, FLAG_OVERFLOW_SHIFT, MAX_LINES_RARE, MAX_LINES_UNBOUNDED, MIN_LINES_MASK,
    MIN_LINES_RARE, OVERFLOW_CLIP, OVERFLOW_ELLIPSIS, OVERFLOW_MIDDLE_ELLIPSIS,
    OVERFLOW_SCALE_DOWN, OVERFLOW_START_ELLIPSIS, OVERFLOW_VISIBLE, RUNTIME_FLAGS_MASK,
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

    pub(crate) fn measured_layout(&self) -> Option<Rc<crate::text::PreparedTextLayout>> {
        self.borrow_node().measured_layout()
    }
}

impl TextModifierNode {
    #[inline]
    fn table_key(&self) -> usize {
        std::ptr::from_ref(self) as usize
    }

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
        self.with_cache(|cache| {
            match cache
                .rare()
                .and_then(|rare| rare.annotated_with_handlers.as_ref())
            {
                Some(shown) => shown == other,
                None => {
                    !other.has_clickable_links()
                        && (Arc::ptr_eq(&self.text, other.render_string())
                            || *self.text == **other.render_string())
                }
            }
        })
    }

    #[inline]
    fn store_measured_widths_in_table(&self, widths: (f32, f32)) {
        let key = self.table_key();
        crate::thread_state::with(|state| {
            state
                .rare_text_measured_widths
                .borrow_mut()
                .insert(key, widths);
        });
        self.set_flag(FLAG_MEASURED_WIDTHS_IN_TABLE);
    }

    #[inline]
    fn clear_measured_widths_table(&self) {
        if (self.flags() & FLAG_MEASURED_WIDTHS_IN_TABLE) != 0 {
            let key = self.table_key();
            crate::thread_state::with(|state| {
                state.rare_text_measured_widths.borrow_mut().remove(&key);
            });
            self.clear_flag(FLAG_MEASURED_WIDTHS_IN_TABLE);
        }
    }

    #[inline]
    fn preserve_inline_measured_widths(&self, cache: &TextLayoutCache) {
        let flags = self.flags();
        if (flags & FLAG_HAS_MEASURED_BOUNDS) != 0
            && (flags & FLAG_MEASURED_WIDTHS_IN_TABLE) == 0
            && let Some(widths) = cache.inline_measured_widths()
        {
            self.store_measured_widths_in_table(widths);
        }
    }

    #[inline]
    fn record_measured_widths_in_cache(&self, cache: &TextLayoutCache, (min_w, max_w): (f32, f32)) {
        let matches_inline =
            cache
                .inline_measured_widths()
                .is_some_and(|(cached_min, cached_max)| {
                    cached_min.to_bits() == min_w.to_bits()
                        && cached_max.to_bits() == max_w.to_bits()
                });
        if matches_inline {
            self.clear_measured_widths_table();
        } else {
            self.store_measured_widths_in_table((min_w, max_w));
        }
    }

    #[inline]
    fn measured_widths(&self) -> (f32, f32) {
        if (self.flags() & FLAG_MEASURED_WIDTHS_IN_TABLE) != 0 {
            let key = self.table_key();
            crate::thread_state::with(|state| {
                state
                    .rare_text_measured_widths
                    .borrow()
                    .get(&key)
                    .copied()
                    .unwrap_or((0.0, 0.0))
            })
        } else {
            self.with_cache(|cache| cache.inline_measured_widths().unwrap_or((0.0, 0.0)))
        }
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
    fn has_measured_bounds(&self) -> bool {
        (self.flags() & FLAG_HAS_MEASURED_BOUNDS) != 0
    }

    #[inline]
    fn set_flag(&self, bit: u8) {
        self.set_flags(self.flags() | bit);
    }

    #[inline]
    fn clear_flag(&self, bit: u8) {
        self.set_flags(self.flags() & !bit);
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
    ) -> crate::text::measure::TextFrame {
        let (min_width, max_width) = bounds.widths;
        crate::text::measure::TextFrame {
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
        style: &Arc<TextStyle>,
        options: TextLayoutOptions,
        density: Density,
    ) {
        let normalized = options.normalized();
        let shared_style = Arc::ptr_eq(&self.style, style);
        let same_style = shared_style || *self.style == **style;
        if self.equals_annotated(&text) && same_style && self.options() == normalized {
            if self.density() != density {
                self.update_density(density);
            }
            return;
        }
        if !shared_style {
            self.style = Arc::clone(style);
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
        self.with_cache(|cache| self.preserve_inline_measured_widths(cache));
        self.text = packed.content;
        self.max_lines = packed.max_lines;
        self.min_lines_and_wrap = packed.min_lines_and_wrap;
        let runtime = (self.flags() & RUNTIME_FLAGS_MASK) | FLAG_CHANGED;
        let next_flags =
            runtime | encode_source_bits(CacheAdmission::Changed, packed.overflow_kind);
        self.density_and_flags
            .set(u16::from_le_bytes([next_flags, packed.density_id]));
        let cache = self.cache.get_mut();
        let retired = crate::render_state::current_app_context().map(|context| {
            cache.retire_into(replaced, &context);
        });
        if retired.is_none() {
            cache.clear();
        }
        cache.replace_rare(packed.rare);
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
                measured_max_height: Cell::new(f32::INFINITY),
                max_lines,
                min_lines,
                rare_density: density,
                annotated_with_handlers: None,
            })));
        }
    }

    // The layout in `bounds`, which the cache holds first: the latest one
    // when it keeps the bounds, else a cached one that takes them, else a
    // new one.
    fn prepared(&self, bounds: TextBounds) -> Rc<crate::text::PreparedTextLayout> {
        let stamp = crate::render_state::text_layout_stamp();
        let cached = self.with_cache(|cache| {
            cache
                .latest_keeps(bounds, stamp)
                .then(|| Rc::clone(cache.latest_layout()))
        });
        if let Some(layout) = cached {
            return layout;
        }
        self.prepare_or_bring_kept(bounds, stamp)
    }

    // Brings an existing cached layout forward or prepares a new one. Out of
    // line: most reads hit the inline latest layout.
    #[inline(never)]
    fn prepare_or_bring_kept(
        &self,
        bounds: TextBounds,
        stamp: (u64, u32),
    ) -> Rc<crate::text::PreparedTextLayout> {
        self.with_cache_mut(|cache| {
            self.populate_cache(cache, bounds, stamp);
            Rc::clone(cache.latest_layout())
        })
    }

    fn populate_cache(&self, cache: &mut TextLayoutCache, bounds: TextBounds, stamp: (u64, u32)) {
        if !cache.is_empty() {
            self.preserve_inline_measured_widths(cache);
            if cache.bring_kept(bounds, stamp) {
                return;
            }
        }
        let spare = cache.pop_if_full();
        let rare = cache.rare();
        let frame = self.frame_with_rare(bounds, rare);
        let content = rare
            .and_then(|rare| rare.annotated_with_handlers.as_ref())
            .map_or(
                crate::text::measure::SharedTextContent::Render(&self.text),
                crate::text::measure::SharedTextContent::Annotated,
            );
        let admission = self.admission();
        let widths = bounds.widths;
        let align = self.style.paragraph_style.text_align;
        let latest = cache.latest_for_stamp(stamp);
        let prepared = match latest.filter(|latest| latest.holds(frame)) {
            Some(latest) => latest.at_widths(widths, align, spare),
            None => {
                let text = crate::text::measure::SharedText {
                    text: content,
                    style: &self.style,
                    style_hash: style_render_hash(&self.style),
                };
                let shaped = latest.map(|latest| &latest.layout);
                crate::text::measure::prepare_shared(&text, frame, admission, shaped)
            }
        };
        cache.push_front(widths.0, stamp, prepared);
    }

    // The size of the layout the cache holds for `bounds` and the max widths
    // that keep it; `None` when the cache holds none.
    fn cached_widths(&self, bounds: TextBounds) -> Option<(Size, cranpose_ui_layout::BoundRange)> {
        let stamp = crate::render_state::text_layout_stamp();
        self.with_cache(|cache| cache.find_kept(bounds, stamp))
    }

    // The widest word of the text: see `crate::text::measure::min_intrinsic_text_width`.
    fn min_intrinsic_text_width(&self) -> f32 {
        let annotated = self.annotated_text();
        crate::text::measure::min_intrinsic_text_width(&annotated, &self.style)
    }

    fn measure_layout(&self, bounds: TextBounds) -> (Size, cranpose_ui_layout::AlignmentLines) {
        self.clear_flag(FLAG_HAS_MEASURED_BOUNDS);
        let stamp = crate::render_state::text_layout_stamp();
        let result = self.with_cache_mut(|cache| {
            if let Some(rare) = cache.rare() {
                rare.measured_max_height.set(bounds.max_height);
            }
            if !cache.latest_keeps(bounds, stamp) {
                self.populate_cache(cache, bounds, stamp);
            }
            let layout = cache.latest_layout();
            let result = (layout.size(), layout.alignment_lines());
            self.record_measured_widths_in_cache(cache, bounds.widths);
            result
        });
        self.set_flag(FLAG_HAS_MEASURED_BOUNDS);
        result
    }

    fn measured_layout(&self) -> Option<Rc<crate::text::PreparedTextLayout>> {
        self.has_measured_bounds().then(|| {
            let max_height = self.with_cache(|cache| {
                cache
                    .rare()
                    .map_or(f32::INFINITY, |rare| rare.measured_max_height.get())
            });
            self.prepared(TextBounds {
                widths: self.measured_widths(),
                max_height,
            })
        })
    }

    // Whether the node shows `text` in `style` with `options` on `density`,
    // as a node made from an element of them does.
    pub(crate) fn shows(
        &self,
        text: &crate::widgets::StaticText,
        style: &Arc<TextStyle>,
        options: TextLayoutOptions,
        density: Density,
    ) -> bool {
        let text_matches = self.with_cache(|cache| {
            let with_handlers = cache
                .rare()
                .and_then(|rare| rare.annotated_with_handlers.as_ref());
            text.is_shown(&self.text, with_handlers)
        });
        text_matches
            && (Arc::ptr_eq(&self.style, style) || *self.style == **style)
            && self.same_options(options)
            && self.density() == density
    }

    // Shows `text` in `style` with `options` on `density`'s grid in place
    // of what the node showed, as an equal element's update does.
    pub(crate) fn show(
        &mut self,
        text: AnnotatedString,
        style: &Arc<TextStyle>,
        options: TextLayoutOptions,
        density: Density,
    ) {
        self.update_source(text, style, options, density);
    }

    /// A text node sized on `density`'s device pixel grid.
    pub fn new(
        text: AnnotatedString,
        style: impl Into<Arc<TextStyle>>,
        options: TextLayoutOptions,
        density: Density,
    ) -> Self {
        Self::with_self_handle(text, style.into(), options, density, WeakNodeHandle::new())
    }

    fn with_self_handle(
        text: AnnotatedString,
        style: Arc<TextStyle>,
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
        if let Some(annotated) = self.with_cache(|cache| {
            cache
                .rare()
                .and_then(|rare| rare.annotated_with_handlers.as_ref())
                .cloned()
        }) {
            return annotated;
        }
        AnnotatedString::from(Arc::clone(&self.text))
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
        self.prepared(TextBounds::between(widths)).size()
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
        let text_size = self.pixel_size(text_size);
        if size != text_size {
            return None;
        }
        let mut height = cranpose_ui_layout::AxisHold::sized(text_size.height);
        // A text that scales down fits the max height it was given.
        if bounds.max_height.is_finite() {
            height.max = height
                .max
                .intersect(cranpose_ui_layout::BoundRange::exactly(bounds.max_height))?;
        }
        Some(cranpose_ui_layout::ConstraintsHold {
            width: cranpose_ui_layout::AxisHold {
                min: cranpose_ui_layout::BoundRange::exactly(constraints.min_width),
                max: cranpose_ui_layout::BoundRange::from(text_size.width).intersect(max_widths)?,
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
        let text_size = self.pixel_size(text_size);

        let width = text_size
            .width
            .clamp(constraints.min_width, constraints.max_width);
        let height = text_size
            .height
            .clamp(constraints.min_height, constraints.max_height);

        cranpose_ui_layout::LayoutModifierMeasureResult::with_size(Size { width, height })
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
