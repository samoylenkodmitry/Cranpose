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
    density::{Density, density_by_id, intern_density},
    text::{
        AnnotatedString, RenderString, TextLayoutOptions, TextStyle, layout_cache::CacheAdmission,
    },
};

// `flags` bits (low byte of `density_and_flags`):
// - bit 0: `measured_widths_in_table` (spilled into `UiThreadState::rare_text_measured_widths`)
// - bit 1: `has_measured_bounds`
// - bit 2: `changed`
// - bits 3..=4: `CacheAdmission`
// - bits 5..=7: `TextOverflow` kind (0..=5)
const FLAG_MEASURED_WIDTHS_IN_TABLE: u8 = 1 << 0;
const FLAG_HAS_MEASURED_BOUNDS: u8 = 1 << 1;
const FLAG_CHANGED: u8 = 1 << 2;
const FLAG_ADMISSION_SHIFT: u8 = 3;
const FLAG_ADMISSION_MASK: u8 = 0b11 << FLAG_ADMISSION_SHIFT;
const FLAG_OVERFLOW_SHIFT: u8 = 5;
const FLAG_OVERFLOW_MASK: u8 = 0b111 << FLAG_OVERFLOW_SHIFT;
const RUNTIME_FLAGS_MASK: u8 =
    FLAG_MEASURED_WIDTHS_IN_TABLE | FLAG_HAS_MEASURED_BOUNDS | FLAG_CHANGED;

// High byte of `density_and_flags`: interned `Density` id (`0..=254` inline,
// `255` stored in `RareTextOptions::rare_density`).
const DENSITY_ID_RARE: u8 = u8::MAX;

// `min_lines_and_wrap` bits:
// - bits 0..=6: `min_lines` (`0..=126` inline, `127 = MIN_LINES_RARE`)
// - bit 7: `soft_wrap`
const SOFT_WRAP_BIT: u8 = 1 << 7;
const MIN_LINES_MASK: u8 = 0x7f;

const OVERFLOW_CLIP: u8 = 0;
const OVERFLOW_ELLIPSIS: u8 = 1;
const OVERFLOW_VISIBLE: u8 = 2;
const OVERFLOW_START_ELLIPSIS: u8 = 3;
const OVERFLOW_MIDDLE_ELLIPSIS: u8 = 4;
const OVERFLOW_SCALE_DOWN: u8 = 5;

// Normalized `max_lines` is always >= 1, so `0` encodes unbounded (`usize::MAX`),
// `1..=254` stay inline, and `255` spills to `RareTextOptions::max_lines`.
const MAX_LINES_UNBOUNDED: u8 = 0;
const MAX_LINES_RARE: u8 = u8::MAX;
const MIN_LINES_RARE: u8 = MIN_LINES_MASK;

#[derive(Debug)]
struct RareTextOptions {
    scale_down_min_sp: f32,
    measured_max_height: Cell<f32>,
    max_lines: u32,
    min_lines: u16,
    rare_density: Density,
    annotated_with_handlers: Option<AnnotatedString>,
}

struct PackedTextState {
    content: Arc<RenderString>,
    density_id: u8,
    overflow_kind: u8,
    max_lines: u8,
    min_lines_and_wrap: u8,
    rare: Option<Box<RareTextOptions>>,
}

#[inline]
fn encode_density_id(density: Density) -> (u8, bool) {
    let id = intern_density(density);
    match u8::try_from(id) {
        Ok(small) if small != DENSITY_ID_RARE => (small, false),
        _ => (DENSITY_ID_RARE, true),
    }
}

#[inline]
const fn encode_source_bits(admission: CacheAdmission, overflow_kind: u8) -> u8 {
    let admission_bits = match admission {
        CacheAdmission::First => 0,
        CacheAdmission::Changed => 1,
        CacheAdmission::Drawn => 2,
    };
    (admission_bits << FLAG_ADMISSION_SHIFT) | (overflow_kind << FLAG_OVERFLOW_SHIFT)
}

#[inline]
const fn encode_min_lines_and_wrap(min_inline: u8, soft_wrap: bool) -> u8 {
    (min_inline & MIN_LINES_MASK) | if soft_wrap { SOFT_WRAP_BIT } else { 0 }
}

#[inline]
const fn decode_admission(flags: u8) -> CacheAdmission {
    match (flags & FLAG_ADMISSION_MASK) >> FLAG_ADMISSION_SHIFT {
        0 => CacheAdmission::First,
        1 => CacheAdmission::Changed,
        _ => CacheAdmission::Drawn,
    }
}

#[inline]
fn encode_overflow(overflow: crate::text::TextOverflow) -> (u8, Option<f32>) {
    match overflow {
        crate::text::TextOverflow::Clip => (OVERFLOW_CLIP, None),
        crate::text::TextOverflow::Ellipsis => (OVERFLOW_ELLIPSIS, None),
        crate::text::TextOverflow::Visible => (OVERFLOW_VISIBLE, None),
        crate::text::TextOverflow::StartEllipsis => (OVERFLOW_START_ELLIPSIS, None),
        crate::text::TextOverflow::MiddleEllipsis => (OVERFLOW_MIDDLE_ELLIPSIS, None),
        crate::text::TextOverflow::ScaleDown { min_font_size_sp } => {
            (OVERFLOW_SCALE_DOWN, Some(min_font_size_sp))
        }
    }
}

#[cold]
#[inline(never)]
fn box_rare_text_options(
    scale_down_min_sp: f32,
    max_lines: u32,
    min_lines: u16,
    rare_density: Density,
    annotated_with_handlers: Option<AnnotatedString>,
) -> Box<RareTextOptions> {
    Box::new(RareTextOptions {
        scale_down_min_sp,
        measured_max_height: Cell::new(f32::INFINITY),
        max_lines,
        min_lines,
        rare_density,
        annotated_with_handlers,
    })
}

#[inline]
fn pack_text_state(
    text: AnnotatedString,
    options: TextLayoutOptions,
    density: Density,
) -> PackedTextState {
    let (overflow_kind, scale_down) = encode_overflow(options.overflow);
    let max_lines_u32 = u32::try_from(options.max_lines).unwrap_or(u32::MAX);
    let min_lines_u16 = u16::try_from(options.min_lines).unwrap_or(u16::MAX);
    let max_inline = if max_lines_u32 == u32::MAX {
        MAX_LINES_UNBOUNDED
    } else if max_lines_u32 > 0 && max_lines_u32 < u32::from(MAX_LINES_RARE) {
        u8::try_from(max_lines_u32).unwrap_or(MAX_LINES_RARE)
    } else {
        MAX_LINES_RARE
    };
    let min_inline = if min_lines_u16 < u16::from(MIN_LINES_RARE) {
        u8::try_from(min_lines_u16).unwrap_or(MIN_LINES_RARE)
    } else {
        MIN_LINES_RARE
    };
    let (density_id, density_is_rare) = encode_density_id(density);
    let has_handlers = text.has_clickable_links();
    let (content, annotated_with_handlers) = if has_handlers {
        (Arc::clone(text.render_string()), Some(text))
    } else {
        (text.into_render_string(), None)
    };
    let rare = (scale_down.is_some()
        || max_inline == MAX_LINES_RARE
        || min_inline == MIN_LINES_RARE
        || density_is_rare
        || has_handlers)
        .then(|| {
            box_rare_text_options(
                scale_down.unwrap_or(1.0),
                max_lines_u32,
                min_lines_u16,
                density,
                annotated_with_handlers,
            )
        });
    PackedTextState {
        content,
        density_id,
        overflow_kind,
        max_lines: max_inline,
        min_lines_and_wrap: encode_min_lines_and_wrap(min_inline, options.soft_wrap),
        rare,
    }
}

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
use cache::{TextBounds, TextLayoutCache};
pub use element::TextModifierElement;
pub(crate) use element::{RecentTextStyles, shared_text_style, style_render_hash};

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
            && let Some(max_w) = cache.inline_zero_min_max_width()
        {
            self.store_measured_widths_in_table((0.0, max_w));
        }
    }

    #[inline]
    fn record_measured_widths(&self, (min_w, max_w): (f32, f32)) {
        let matches_inline = min_w.to_bits() == 0
            && self.with_cache(|cache| {
                cache
                    .inline_zero_min_max_width()
                    .is_some_and(|cached| cached.to_bits() == max_w.to_bits())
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
            (
                0.0,
                self.with_cache(|cache| cache.inline_zero_min_max_width().unwrap_or(0.0)),
            )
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
    fn overflow(&self) -> crate::text::TextOverflow {
        match (self.flags() & FLAG_OVERFLOW_MASK) >> FLAG_OVERFLOW_SHIFT {
            OVERFLOW_CLIP => crate::text::TextOverflow::Clip,
            OVERFLOW_ELLIPSIS => crate::text::TextOverflow::Ellipsis,
            OVERFLOW_VISIBLE => crate::text::TextOverflow::Visible,
            OVERFLOW_START_ELLIPSIS => crate::text::TextOverflow::StartEllipsis,
            OVERFLOW_MIDDLE_ELLIPSIS => crate::text::TextOverflow::MiddleEllipsis,
            _ => crate::text::TextOverflow::ScaleDown {
                min_font_size_sp: self
                    .with_cache(|cache| cache.rare().map_or(1.0, |rare| rare.scale_down_min_sp)),
            },
        }
    }

    #[inline]
    fn max_lines_value(&self) -> usize {
        match self.max_lines {
            MAX_LINES_UNBOUNDED => usize::MAX,
            MAX_LINES_RARE => self.with_cache(|cache| {
                cache
                    .rare()
                    .map_or(usize::MAX, |rare| rare.max_lines as usize)
            }),
            inline => usize::from(inline),
        }
    }

    #[inline]
    fn min_lines_value(&self) -> usize {
        let inline = self.min_lines_and_wrap & MIN_LINES_MASK;
        if inline == MIN_LINES_RARE {
            self.with_cache(|cache| cache.rare().map_or(1, |rare| usize::from(rare.min_lines)))
        } else {
            usize::from(inline)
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
    fn frame(&self, bounds: TextBounds) -> crate::text::measure::TextFrame {
        let (min_width, max_width) = bounds.widths;
        crate::text::measure::TextFrame {
            min_width,
            max_width,
            max_height: bounds.max_height,
            options: self.options(),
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
        let packed = pack_text_state(text, normalized, density);
        if !shared_style {
            self.style = Arc::clone(style);
        }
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
        let kept = self.with_cache_mut(|cache| {
            self.preserve_inline_measured_widths(cache);
            cache
                .bring_kept(bounds, stamp)
                .then(|| Rc::clone(cache.latest_layout()))
        });
        if let Some(layout) = kept {
            return layout;
        }
        let frame = self.frame(bounds);
        let annotated = self.annotated_text();
        let admission = self.admission();
        self.with_cache_mut(|cache| {
            let widths = bounds.widths;
            let align = self.style.paragraph_style.text_align;
            let spare = cache.pop_if_full();
            let latest = cache.latest_for_stamp(stamp);
            let prepared = match latest.filter(|latest| latest.holds(frame)) {
                Some(latest) => latest.at_widths(widths, align, spare),
                None => {
                    let style_hash = style_render_hash(&self.style);
                    let text = crate::text::measure::SharedText {
                        text: &annotated,
                        style: &self.style,
                        style_hash,
                    };
                    let shaped = latest.map(|latest| &latest.layout);
                    crate::text::measure::prepare_shared(&text, frame, admission, shaped)
                }
            };
            cache.push_front(widths.0, stamp, Rc::clone(&prepared));
            prepared
        })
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
        self.with_cache(|cache| {
            if let Some(rare) = cache.rare() {
                rare.measured_max_height.set(bounds.max_height);
            }
        });
        let prepared = self.prepared(bounds);
        let result = (prepared.size(), prepared.alignment_lines());
        self.record_measured_widths(bounds.widths);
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
        TextBounds {
            widths: (constraints.min_width.max(0.0), constraints.max_width),
            max_height: crate::text::measure::TextFrame::fitted_height(
                self.options(),
                constraints.max_height,
            ),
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
        TextLayoutOptions {
            overflow: self.overflow(),
            soft_wrap: self.soft_wrap(),
            max_lines: self.max_lines_value(),
            min_lines: self.min_lines_value(),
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
