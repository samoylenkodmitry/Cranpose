use std::{
    cell::{Cell, Ref, RefCell},
    hash::{Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

use cranpose_core::PackedU64;
use cranpose_foundation::{
    Constraints, DelegatableNode, DrawModifierNode, InvalidationKind, LayoutModifierNode,
    Measurable, ModifierNode, ModifierNodeContext, ModifierNodeElement, NodeCapabilities,
    NodeHandle, NodeState, SemanticsConfiguration, SemanticsNode, Size, WeakNodeHandle,
};
use smallvec::SmallVec;

use crate::{
    density::Density,
    text::{
        AnnotatedString, TextLayoutOptions, TextStyle, layout_cache::CacheAdmission,
        recent_values::RecentValues,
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
#[derive(Debug)]
pub struct TextModifierNode {
    layout: TextPreparedLayoutOwner,
    density: Density,
    state: NodeState,
    self_handle: WeakNodeHandle<Self>,
}

const PREPARED_LAYOUT_CACHE_CAPACITY: usize = 4;

// The widths a text lays out between, and the height a text that scales
// down fits in: no limit for any other text.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TextBounds {
    widths: (f32, f32),
    max_height: f32,
}

impl TextBounds {
    // Between `widths`, with no height limit, as an intrinsic size asks.
    fn between(widths: (f32, f32)) -> Self {
        Self {
            widths,
            max_height: f32::INFINITY,
        }
    }
}

#[derive(Clone, Debug)]
struct TextPreparedLayoutCacheEntry {
    min_width: f32,
    // The max widths at which the text laid out from `min_width` gives
    // `layout` again.
    max_widths: cranpose_ui_layout::BoundRange,
    text_generation: PackedU64,
    font_scale_fingerprint: u32,
    layout: Rc<crate::text::PreparedTextLayout>,
}

impl TextPreparedLayoutCacheEntry {
    fn new(
        min_width: f32,
        (text_generation, font_scale_fingerprint): (u64, u32),
        layout: Rc<crate::text::PreparedTextLayout>,
    ) -> Self {
        Self {
            min_width,
            max_widths: layout.max_widths_kept(min_width),
            text_generation: PackedU64::new(text_generation),
            font_scale_fingerprint,
            layout,
        }
    }

    // Whether the layout stands for the text laid out in `bounds` as it is:
    // its lines and size the same.
    fn keeps(&self, bounds: TextBounds, stamp: (u64, u32)) -> bool {
        let (min_width, max_width) = bounds.widths;
        self.min_width.to_bits() == min_width.to_bits()
            && (self.text_generation.get(), self.font_scale_fingerprint) == stamp
            && self.max_widths.contains(max_width)
            && self.layout.fitted_in(bounds.max_height)
    }
}

// A text node's text and its prepared layouts, stored inline on
// `TextModifierNode` so the node and its slices share the modifier chain's
// single `Rc<RefCell<dyn ModifierNode>>` allocation. `source` mutates only
// under `&mut self` (in `show`/`update`), while `cache` holds interior
// mutability for `&self` layout and draw reads.
#[derive(Debug)]
struct TextPreparedLayoutOwner {
    source: TextLayoutSource,
    cache: RefCell<SmallVec<[TextPreparedLayoutCacheEntry; 1]>>,
    measured_bounds: Cell<TextBounds>,
    has_measured_bounds: Cell<bool>,
    // Whether the text changed in place since a hold was last asked of it:
    // a text that changes as a ticker's does measures again each frame,
    // which no hold spares, so it gives none.
    changed: Cell<bool>,
}

const _: () = assert!(
    size_of::<TextPreparedLayoutOwner>() <= 112,
    "TextPreparedLayoutOwner stays at most 112 B"
);

// What a text is laid out from. Inlining the layout options puts `min_lines`,
// `soft_wrap` and `admission` in one 4-byte slot with no padding.
#[derive(Debug)]
struct TextLayoutSource {
    text: AnnotatedString,
    style: Arc<TextStyle>,
    style_hash: PackedU64,
    overflow: crate::text::TextOverflow,
    max_lines: u32,
    min_lines: u16,
    soft_wrap: bool,
    // How the text service's shared cache keeps the layouts: those of a
    // text changed in place, as a ticker's is every frame, once it comes
    // back.
    admission: CacheAdmission,
}

impl TextLayoutSource {
    fn pack_options(options: TextLayoutOptions) -> (crate::text::TextOverflow, u32, u16, bool) {
        (
            options.overflow,
            u32::try_from(options.max_lines).unwrap_or(u32::MAX),
            u16::try_from(options.min_lines).unwrap_or(u16::MAX),
            options.soft_wrap,
        )
    }

    fn same_options(&self, options: TextLayoutOptions) -> bool {
        let (overflow, max_lines, min_lines, soft_wrap) = Self::pack_options(options);
        self.overflow == overflow
            && self.max_lines == max_lines
            && self.min_lines == min_lines
            && self.soft_wrap == soft_wrap
    }

    fn options(&self) -> TextLayoutOptions {
        TextLayoutOptions {
            overflow: self.overflow,
            soft_wrap: self.soft_wrap,
            max_lines: if self.max_lines == u32::MAX {
                usize::MAX
            } else {
                self.max_lines as usize
            },
            min_lines: usize::from(self.min_lines),
        }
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
}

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

impl TextPreparedLayoutOwner {
    fn new(text: AnnotatedString, style: Arc<TextStyle>, options: TextLayoutOptions) -> Self {
        let style_hash = PackedU64::new(style_render_hash(&style));
        let (overflow, max_lines, min_lines, soft_wrap) =
            TextLayoutSource::pack_options(options.normalized());
        Self {
            source: TextLayoutSource {
                text,
                style,
                style_hash,
                overflow,
                max_lines,
                min_lines,
                soft_wrap,
                admission: CacheAdmission::First,
            },
            cache: RefCell::new(SmallVec::new()),
            measured_bounds: Cell::new(TextBounds::between((0.0, 0.0))),
            has_measured_bounds: Cell::new(false),
            changed: Cell::new(false),
        }
    }

    // Lays the text out from `text`, `style` and normalized `options` from
    // now on, dropping the layouts prepared from the old ones. The source
    // takes the element's style even when it equals the current one, so
    // the element, the source and the layouts prepared next share one
    // copy; the old one leaves with the layouts that hold it.
    fn update(
        &mut self,
        text: AnnotatedString,
        style: &Arc<TextStyle>,
        options: TextLayoutOptions,
    ) {
        let (overflow, max_lines, min_lines, soft_wrap) = TextLayoutSource::pack_options(options);
        let source = &mut self.source;
        let shared_style = Arc::ptr_eq(&source.style, style);
        let same_style = shared_style || *source.style == **style;
        if source.text == text
            && same_style
            && source.overflow == overflow
            && source.max_lines == max_lines
            && source.min_lines == min_lines
            && source.soft_wrap == soft_wrap
        {
            return;
        }
        if !same_style {
            source.style_hash = PackedU64::new(style_render_hash(style));
        }
        if !shared_style {
            source.style = Arc::clone(style);
        }
        let replaced = std::mem::replace(&mut source.text, text);
        source.overflow = overflow;
        source.max_lines = max_lines;
        source.min_lines = min_lines;
        source.soft_wrap = soft_wrap;
        source.admission = CacheAdmission::Changed;
        let cache = self.cache.get_mut();
        let retired = crate::render_state::current_app_context().map(|context| {
            let layouts = cache.drain(..).map(|entry| entry.layout);
            context.text.retire(replaced, layouts);
        });
        if retired.is_none() {
            cache.clear();
        }
        self.changed.set(true);
    }

    fn options(&self) -> TextLayoutOptions {
        self.source.options()
    }

    // The layout in `bounds`, which the cache holds first: the latest one
    // when it keeps the bounds, else a cached one that takes them, else a
    // new one. The reader holds the cache borrowed, and no callback runs
    // while it is.
    fn prepared(&self, bounds: TextBounds) -> Ref<'_, Rc<crate::text::PreparedTextLayout>> {
        let stamp = crate::render_state::text_layout_stamp();
        {
            let cache = self.cache.borrow();
            if cache
                .first()
                .is_some_and(|latest| latest.keeps(bounds, stamp))
            {
                return Ref::map(cache, |cache| &cache[0].layout);
            }
        }
        if !self.bring_kept(bounds, stamp) {
            self.prepare(bounds, stamp);
        }
        Ref::map(self.cache.borrow(), |cache| &cache[0].layout)
    }

    // Puts first a cached layout that takes `bounds`: the latest one, which
    // nothing else holds, realigned in place where it breaks into the same
    // lines there, as a width that animates asks for each frame, or one the
    // cache keeps. False when none does.
    fn bring_kept(&self, bounds: TextBounds, stamp: (u64, u32)) -> bool {
        let widths = bounds.widths;
        let mut cache = self.cache.borrow_mut();
        let Some(latest) = cache.first_mut() else {
            return false;
        };
        // Its style, equal to the source's, gives the alignment.
        if (latest.text_generation.get(), latest.font_scale_fingerprint) == stamp
            && latest.layout.fitted_in(bounds.max_height)
            && let Some(prepared) = Rc::get_mut(&mut latest.layout)
            && prepared.try_realign(widths, prepared.visual_style.paragraph_style.text_align)
        {
            latest.min_width = widths.0;
            latest.max_widths = prepared.max_widths_kept(widths.0);
            return true;
        }
        let Some(index) = cache.iter().position(|entry| entry.keeps(bounds, stamp)) else {
            return false;
        };
        cache[..=index].rotate_right(1);
        true
    }

    // Prepares a layout in `bounds` that no cached one keeps, which the
    // cache then holds first. Out of line: most reads take a cached layout.
    #[inline(never)]
    fn prepare(&self, bounds: TextBounds, stamp: (u64, u32)) {
        let mut cache = self.cache.borrow_mut();
        let frame = self.source.frame(bounds);
        let widths = bounds.widths;
        let align = self.source.style.paragraph_style.text_align;
        // A layout at new widths takes the allocation of the one the full
        // cache lets go, as a width that animates asks for one every frame.
        let spare = (cache.len() >= PREPARED_LAYOUT_CACHE_CAPACITY)
            .then(|| cache.pop())
            .flatten()
            .map(|entry| entry.layout);
        // The cache holds layouts of this source only: the latest one, on
        // the fonts of now, takes the widths when it breaks into the same
        // lines there, as a width animates, or gives its glyphs to the new
        // one.
        let latest = cache
            .first()
            .filter(|entry| (entry.text_generation.get(), entry.font_scale_fingerprint) == stamp)
            .map(|entry| &entry.layout);
        let prepared = match latest.filter(|latest| latest.holds(frame)) {
            Some(latest) => latest.at_widths(widths, align, spare),
            None => {
                let text = crate::text::measure::SharedText {
                    text: &self.source.text,
                    style: &self.source.style,
                    style_hash: self.source.style_hash.get(),
                };
                let shaped = latest.map(|latest| &latest.layout);
                crate::text::measure::prepare_shared(&text, frame, self.source.admission, shaped)
            }
        };
        if Arc::ptr_eq(&prepared.visual_style, &self.source.style) {
            prepared.set_visual_style_hash(self.source.style_hash);
        }

        cache.insert(
            0,
            TextPreparedLayoutCacheEntry::new(widths.0, stamp, prepared),
        );
        cache.truncate(PREPARED_LAYOUT_CACHE_CAPACITY);
    }

    // The size of the layout the cache holds for `bounds` and the max widths
    // that keep it; `None` when the cache holds none.
    fn cached_widths(&self, bounds: TextBounds) -> Option<(Size, cranpose_ui_layout::BoundRange)> {
        let stamp = crate::render_state::text_layout_stamp();
        let cache = self.cache.borrow();
        let entry = cache.iter().find(|entry| entry.keeps(bounds, stamp))?;
        Some((entry.layout.size(), entry.max_widths))
    }

    // The widest word of the text: see `crate::text::measure::min_intrinsic_text_width`.
    fn min_intrinsic_width(&self) -> f32 {
        crate::text::measure::min_intrinsic_text_width(&self.source.text, &self.source.style)
    }

    fn measure_text_content(&self, widths: (f32, f32)) -> Size {
        self.prepared(TextBounds::between(widths)).size()
    }

    fn measure_layout(&self, bounds: TextBounds) -> (Size, cranpose_ui_layout::AlignmentLines) {
        self.measured_bounds.set(bounds);
        self.has_measured_bounds.set(true);
        let prepared = self.prepared(bounds);
        (prepared.size(), prepared.alignment_lines())
    }

    fn measured_layout(&self) -> Option<Rc<crate::text::PreparedTextLayout>> {
        self.has_measured_bounds
            .get()
            .then(|| Rc::clone(&self.prepared(self.measured_bounds.get())))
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

    pub(crate) fn annotated_text(&self) -> Ref<'_, AnnotatedString> {
        Ref::map(self.borrow_node(), |node| &node.layout.source.text)
    }

    pub(crate) fn style(&self) -> Ref<'_, TextStyle> {
        Ref::map(self.borrow_node(), |node| &*node.layout.source.style)
    }

    pub(crate) fn options(&self) -> TextLayoutOptions {
        self.borrow_node().layout.options()
    }

    pub(crate) fn measured_layout(&self) -> Option<Rc<crate::text::PreparedTextLayout>> {
        self.borrow_node().layout.measured_layout()
    }
}

impl TextModifierNode {
    // Whether the node shows `text` in `style` with `options` on `density`,
    // as a node made from an element of them does.
    pub(crate) fn shows(
        &self,
        text: &crate::widgets::StaticText,
        style: &Arc<TextStyle>,
        options: TextLayoutOptions,
        density: Density,
    ) -> bool {
        let source = &self.layout.source;
        text.is(&source.text)
            && (Arc::ptr_eq(&source.style, style) || *source.style == **style)
            && source.same_options(options)
            && self.density == density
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
        self.density = density;
        self.layout.update(text, style, options);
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
        Self {
            layout: TextPreparedLayoutOwner::new(text, style, options),
            density,
            state: NodeState::new(),
            self_handle,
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
    fn pixel_size(&self, size: Size) -> Size {
        Size {
            width: self.density.ceil(size.width),
            height: self.density.ceil(size.height),
        }
    }

    // The bounds the text lays out in under `constraints`: Compose's
    // `finalConstraints` read the min and the max width, and a text that
    // scales down fits the max height.
    fn bounds(&self, constraints: Constraints) -> TextBounds {
        TextBounds {
            widths: (constraints.min_width.max(0.0), constraints.max_width),
            max_height: crate::text::measure::TextFrame::fitted_height(
                self.layout.options(),
                constraints.max_height,
            ),
        }
    }

    /// Returns the plain text of the node.
    pub fn text(&self) -> &str {
        self.layout.source.text.text()
    }

    /// Returns the node's text with its span styles and annotations.
    pub fn annotated_text(&self) -> AnnotatedString {
        self.layout.source.text.clone()
    }

    /// Returns the style the text lays out with.
    pub fn style(&self) -> &TextStyle {
        &self.layout.source.style
    }

    /// Returns the layout options: overflow, soft wrap, and minimum and maximum lines.
    pub fn options(&self) -> TextLayoutOptions {
        self.layout.options()
    }

    fn measure_text_content(&self, widths: (f32, f32)) -> Size {
        self.layout.measure_text_content(widths)
    }
}

impl DelegatableNode for TextModifierNode {
    fn node_state(&self) -> &NodeState {
        &self.state
    }
}

impl ModifierNode for TextModifierNode {
    fn on_attach(&mut self, context: &mut dyn ModifierNodeContext) {
        context.invalidate(InvalidationKind::Layout);
        context.invalidate(InvalidationKind::Draw);
        context.invalidate(InvalidationKind::Semantics);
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
        if self.layout.changed.take() {
            return None;
        }
        let bounds = self.bounds(constraints);
        let (text_size, max_widths) = self.layout.cached_widths(bounds)?;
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
        let (text_size, alignment_lines) = self.layout.measure_layout(self.bounds(constraints));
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
        self.density.ceil(self.layout.min_intrinsic_width())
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

/// Element that creates and updates TextModifierNode instances.
///
/// This follows the modifier element pattern where the element is responsible for:
/// - Creating new nodes (via `create`)
/// - Updating existing nodes when properties change (via `update`)
/// - Declaring capabilities (LAYOUT | DRAW | SEMANTICS)
///
/// Matches Jetpack Compose: `TextStringSimpleElement` in BasicText.kt
#[derive(Debug, Clone)]
pub struct TextModifierElement {
    text: AnnotatedString,
    /// One copy for every text composed with an equal style: see
    /// [`shared_text_style`].
    style: Arc<TextStyle>,
    options: TextLayoutOptions,
    density: Density,
}

impl TextModifierElement {
    /// A text laid out on `density`'s device pixel grid, the composition's
    /// [`crate::density::density`] where a `Text` is composed.
    #[expect(
        clippy::needless_pass_by_value,
        reason = "Compose's Text takes its style by value; the function shares it without a copy"
    )]
    pub fn new(
        text: AnnotatedString,
        style: TextStyle,
        options: TextLayoutOptions,
        density: Density,
    ) -> Self {
        Self::with_shared_style(text, shared_text_style(&style), options, density)
    }

    /// [`Self::new`] for a style [`shared_text_style`] already shared.
    pub(crate) fn with_shared_style(
        text: AnnotatedString,
        style: Arc<TextStyle>,
        options: TextLayoutOptions,
        density: Density,
    ) -> Self {
        Self {
            text,
            style,
            options: options.normalized(),
            density,
        }
    }

    // Whether the element shows `text` in `style` with `options` on `density`.
    fn shows(
        &self,
        text: &AnnotatedString,
        style: &Arc<TextStyle>,
        options: TextLayoutOptions,
        density: Density,
    ) -> bool {
        self.text == *text
            && (Arc::ptr_eq(&self.style, style) || self.style == *style)
            && self.options == options
            && self.density == density
    }
}

impl PartialEq for TextModifierElement {
    fn eq(&self, other: &Self) -> bool {
        self.shows(&other.text, &other.style, other.options, other.density)
    }
}

/// How many recent text styles [`shared_text_style`] keeps.
const SHARED_TEXT_STYLES: usize = 16;

// A text style recently composed, which [`shared_text_style`] shares, and
// its render hash, which each text node of the style keys its layouts by.
pub(crate) struct SharedTextStyle {
    style: Arc<TextStyle>,
    render_hash: u64,
}

// The text styles recently composed, which [`shared_text_style`] shares.
pub(crate) type RecentTextStyles = RecentValues<SharedTextStyle, SHARED_TEXT_STYLES>;

// `style` shared with the texts recently composed with an equal one, so a
// screen of texts in a few styles keeps a few copies, not one a text, and
// a node updated to an element of the same style compares pointers. A
// style none of the kept `SHARED_TEXT_STYLES` equals gets a copy of its
// own, kept first; the last kept one goes. Read by reference: a style is
// some 300 bytes, which a move would copy at each text composed.
pub(crate) fn shared_text_style(style: &TextStyle) -> Arc<TextStyle> {
    crate::thread_state::with(|state| {
        let mut recent = state.recent_text_styles.borrow_mut();
        if let Some(kept) = recent.find(|kept| *kept.style == *style) {
            return Arc::clone(&kept.style);
        }
        let kept = recent.keep(SharedTextStyle {
            style: Arc::new(style.clone()),
            render_hash: style.render_hash(),
        });
        Arc::clone(&kept.style)
    })
}

// The render hash of `style`: the one kept with it while it is a shared
// style, which every text of a screen in a few styles is, or its own.
fn style_render_hash(style: &Arc<TextStyle>) -> u64 {
    let kept = crate::thread_state::with(|state| {
        state
            .recent_text_styles
            .borrow()
            .peek(|kept| Arc::ptr_eq(&kept.style, style))
            .map(|kept| kept.render_hash)
    });
    kept.unwrap_or_else(|| style.render_hash())
}

impl Hash for TextModifierElement {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text.render_hash().hash(state);
        self.options.hash(state);
        self.density.density().to_bits().hash(state);
    }
}

impl ModifierNodeElement for TextModifierElement {
    type Node = TextModifierNode;
    const FROM_NODE: Option<fn(&TextModifierNode) -> Self> = Some(|node| {
        let source = &node.layout.source;
        Self {
            text: source.text.clone(),
            style: Arc::clone(&source.style),
            options: source.options(),
            density: node.density,
        }
    });

    const NEEDS_SELF_HANDLE: bool = true;

    fn create(&self) -> Self::Node {
        TextModifierNode::new(
            self.text.clone(),
            Arc::clone(&self.style),
            self.options,
            self.density,
        )
    }

    fn create_with_handle(&self, handle: &WeakNodeHandle<Self::Node>) -> Self::Node {
        TextModifierNode::with_self_handle(
            self.text.clone(),
            Arc::clone(&self.style),
            self.options,
            self.density,
            handle.clone(),
        )
    }

    fn update(&self, node: &mut Self::Node) {
        node.show(self.text.clone(), &self.style, self.options, self.density);
    }

    fn equals_node(&self, node: &TextModifierNode) -> bool {
        let source = &node.layout.source;
        self.shows(&source.text, &source.style, source.options(), node.density)
    }

    fn capabilities(&self) -> NodeCapabilities {
        NodeCapabilities::LAYOUT | NodeCapabilities::DRAW | NodeCapabilities::SEMANTICS
    }
}

#[cfg(test)]
#[path = "tests/text_modifier_node_tests.rs"]
mod tests;
