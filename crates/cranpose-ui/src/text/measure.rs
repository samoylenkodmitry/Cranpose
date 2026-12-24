use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::Rc,
    sync::Arc,
};

use cranpose_core::collections::pass_aged::{IDLE_PASSES, PassAgedCache};
#[cfg(feature = "text-hyphenation")]
use cranpose_text::HyphenationDictionary;
use cranpose_text::{
    AdvanceRounding, CaretDirection, FontExtent, FontFamily, FontFamilyResolver, FontRequest,
    FontStyle, FontWeight, LayoutInput, MultiParagraphInput, ParagraphIntrinsics, RenderString,
    Retired, TextLayout, TextLayouter, paragraph_line_box,
};
use cranpose_ui_graphics::{DEFAULT_FONT_SIZE, MemoryHeadroom, Point, Rect, Size};

pub use super::prepared_text_layout::PreparedTextLayout;
use super::{
    AnnotatedString, LineBox, SharedTextStyle,
    layout_cache::{CacheAdmission, Cached, LayoutCache, Miss},
    layout_input::{ParagraphSpans, SharedLengths, TextUnits},
    layout_options::{TextLayoutOptions, TextOverflow},
    scaled_drawing::scaled_drawing,
    short_plain_interner::{SHORT_PLAIN_MAX_BYTES, ShortPlainInterner},
    style::TextStyle,
    text_frame::TextFrame,
    text_key::TextKey,
};
use crate::{density::Density, font_scale::FontScaleCurve, text_layout_result::TextLayoutResult};

const TEXT_INTRINSICS_CACHE_CAPACITY: usize = 1024;
// The most retired layouts and strings kept. A layout a text gave up stays
// in the scene until the next frame is drawn, so the next frame's texts take
// the layouts retired the frame before: the pool holds two frames of
// changed texts, the gauntlet's 480 a frame among them.
const RETIRED_LAYOUTS: usize = 4096;
const RETIRED_STRINGS: usize = 4096;
const SCALE_DOWN_SEARCH_STEPS: usize = 14;

/// Size of a laid-out text. Distances are in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMetrics {
    /// The paragraph's width, within the widths it was laid out between.
    pub width: f32,
    /// Height of all lines together.
    pub height: f32,
    /// The distance from the first line's baseline down to the next line's.
    pub line_height: f32,
    /// Number of lines, at least the minimum the options ask for.
    pub line_count: usize,
}

/// The text and style a layout is prepared from: borrowed, which the layout
/// copies, or shared with the node that holds them.
#[derive(Clone, Copy)]
enum LayoutSource<'a> {
    Borrowed {
        text: &'a AnnotatedString,
        style: &'a TextStyle,
    },
    Shared {
        text: &'a SharedText<'a>,
        // A layout of the text in the style at other widths, whose glyphs a
        // new layout takes in place of shaping the text again.
        shaped: Option<&'a TextLayout>,
    },
}

#[derive(Clone, Copy)]
pub(crate) enum SharedTextContent<'a> {
    Annotated(&'a AnnotatedString),
    Render(&'a Arc<RenderString>),
}

impl SharedTextContent<'_> {
    #[inline]
    fn render_string(&self) -> &RenderString {
        match self {
            Self::Annotated(text) => text.render_string(),
            Self::Render(render) => render,
        }
    }
}

// A text and the style a node shows it in.
pub(crate) struct SharedText<'a> {
    pub(crate) text: SharedTextContent<'a>,
    pub(crate) style: &'a SharedTextStyle,
}

impl LayoutSource<'_> {
    #[inline]
    fn render_string(&self) -> &RenderString {
        match self {
            Self::Borrowed { text, .. } => text.render_string(),
            Self::Shared { text, .. } => text.text.render_string(),
        }
    }

    fn with_annotated<R>(&self, f: impl FnOnce(&AnnotatedString) -> R) -> R {
        match self {
            Self::Borrowed { text, .. }
            | Self::Shared {
                text:
                    SharedText {
                        text: SharedTextContent::Annotated(text),
                        ..
                    },
                ..
            } => f(text),
            Self::Shared {
                text:
                    SharedText {
                        text: SharedTextContent::Render(render),
                        ..
                    },
                ..
            } => {
                let annotated = AnnotatedString::from(Arc::clone(render));
                f(&annotated)
            }
        }
    }

    fn style(&self) -> &TextStyle {
        match self {
            Self::Borrowed { style, .. } => style,
            Self::Shared { text, .. } => text.style,
        }
    }

    fn shared_style(&self) -> SharedTextStyle {
        match self {
            Self::Borrowed { style, .. } => SharedTextStyle::new((*style).clone()),
            Self::Shared { text, .. } => text.style.clone(),
        }
    }

    fn style_hash(&self) -> u64 {
        match self {
            Self::Borrowed { style, .. } => style.render_hash(),
            Self::Shared { text, .. } => text.style.render_hash(),
        }
    }

    fn shaped(&self) -> Option<&TextLayout> {
        match self {
            Self::Borrowed { .. } => None,
            Self::Shared { shaped, .. } => *shaped,
        }
    }
}

/// The app's fonts and the text engine its text lays out with, and the
/// layouts and intrinsic widths recent passes used.
pub(crate) struct TextService {
    /// Whether a frame started since the last pass began: the first use of
    /// the service outside a layout pass then begins one.
    pass_owed: Cell<bool>,
    fonts: RefCell<FontFamilyResolver>,
    // What rounds in a paragraph of `TextMotion::Static`.
    static_advances: Cell<AdvanceRounding>,
    layouter: RefCell<TextLayouter>,
    layouts: RefCell<LayoutCache>,
    intrinsics: RefCell<PassAgedCache<TextKey, ParagraphIntrinsics>>,
    // The prepared layouts of texts that changed: a layout whose lines no
    // scene or packet holds any more takes a new text in its allocation and
    // in its lines' storage.
    retired: RefCell<Retired<Rc<PreparedTextLayout>>>,
    retired_strings: RefCell<Retired<Arc<RenderString>>>,
    // Short plain strings seen during initial node creation, shared across
    // repeated sibling texts without pinning steady-state dynamic updates.
    plain_strings: RefCell<ShortPlainInterner>,
}

impl TextService {
    pub(crate) fn new() -> Self {
        Self {
            pass_owed: Cell::new(false),
            fonts: RefCell::new(default_fonts()),
            static_advances: Cell::default(),
            layouter: RefCell::new(TextLayouter::default()),
            layouts: RefCell::new(LayoutCache::new()),
            intrinsics: RefCell::new(PassAgedCache::with_capacity_at_least_one(
                TEXT_INTRINSICS_CACHE_CAPACITY,
            )),
            retired: RefCell::new(Retired::new(RETIRED_LAYOUTS)),
            retired_strings: RefCell::new(Retired::new(RETIRED_STRINGS)),
            plain_strings: RefCell::new(ShortPlainInterner::new()),
        }
    }

    /// Lays text out with `fonts` from now on.
    pub(crate) fn set_fonts(&self, fonts: FontFamilyResolver) {
        self.layouter.borrow_mut().forget_faces();
        *self.fonts.borrow_mut() = fonts;
        self.forget_layouts();
    }

    // Rounds the advances of text that does not move as `advances` says
    // from now on; whether that changed.
    pub(crate) fn set_static_advances(&self, advances: AdvanceRounding) -> bool {
        let changed = self.static_advances.replace(advances) != advances;
        if changed {
            self.forget_layouts();
        }
        changed
    }

    // Hyphenates in the languages of `dictionaries` from now on; whether that
    // changed.
    #[cfg(feature = "text-hyphenation")]
    pub(super) fn hyphenate_in(&self, dictionaries: &'static [HyphenationDictionary]) -> bool {
        let mut layouter = self.layouter.borrow_mut();
        let changed = layouter.hyphenator_mut().set_dictionaries(dictionaries);
        if changed {
            self.forget_layouts();
        }
        changed
    }

    fn forget_layouts(&self) {
        self.layouts.borrow_mut().clear();
        self.intrinsics.borrow_mut().clear();
    }

    // The layout of `source` in `frame` with sizes in `units`: a cached one
    // that breaks into the same lines, aligned to the frame's widths, or a
    // new one.
    fn prepare(
        &self,
        source: LayoutSource<'_>,
        frame: TextFrame,
        (units, admission): (TextUnits, CacheAdmission),
    ) -> Rc<PreparedTextLayout> {
        let style = source.style();
        let key = TextKey::of_render_string(
            source.render_string(),
            source.style_hash(),
            frame.options,
            units,
        );
        let cached = key.map(|key| {
            let cached = self
                .layouts
                .borrow_mut()
                .cached(key, frame, (style, admission));
            (key, cached)
        });
        let missed = match cached {
            Some((_, Cached::Held(prepared))) => return prepared,
            Some((key, Cached::Missed(miss))) => Some((key, miss)),
            None => None,
        };
        self.prepare_missed(source, frame, (units, admission), missed)
    }

    // Lays out `source` the cache did not hold and keeps it as `missed`
    // says. Out of line: a text that shows what it showed before stops
    // before it, and inlined it takes room in the cache's lookup.
    #[inline(never)]
    fn prepare_missed(
        &self,
        source: LayoutSource<'_>,
        frame: TextFrame,
        (units, admission): (TextUnits, CacheAdmission),
        missed: Option<(TextKey, Miss)>,
    ) -> Rc<PreparedTextLayout> {
        let prepared = self
            .lay_out_retired(&source, frame, units)
            .unwrap_or_else(|| {
                let style = source.shared_style();
                source.with_annotated(|text| {
                    Rc::new(self.lay_out(text, style, frame, (units, source.shaped())))
                })
            });
        if let Some((key, miss)) = missed {
            let let_go = self
                .layouts
                .borrow_mut()
                .keep(key, &prepared, (miss, admission));
            if let Some(layout) = let_go {
                self.retire_evicted(layout);
            }
        }
        prepared
    }

    // Keeps `text` and `layouts`, what a text that changed gave up, for the
    // next changed texts.
    pub(crate) fn retire(
        &self,
        text: AnnotatedString,
        layouts: impl IntoIterator<Item = Rc<PreparedTextLayout>>,
    ) {
        // A layout something else holds, as the shared cache does, stays
        // with it and with the string it was laid out from: no changed text
        // could take that string while it does. A layout the text alone held
        // lets go of its string, which the text gives up below.
        let mut kept_string = false;
        {
            let mut retired = self.retired.borrow_mut();
            for mut layout in layouts {
                match Rc::get_mut(&mut layout) {
                    Some(free) => {
                        free.take_text();
                        retired.retire(layout);
                    }
                    None => kept_string |= Arc::ptr_eq(&layout.text, text.render_string()),
                }
            }
        }
        if !kept_string {
            self.retired_strings.borrow_mut().retire_text(text);
        }
    }

    // Keeps `layout`, which the shared cache let go, for the next changed
    // texts when nothing else holds it, and its string when nothing else
    // holds that. Out of line: few misses make the cache let go a layout
    // that nothing else holds.
    #[inline(never)]
    fn retire_evicted(&self, mut layout: Rc<PreparedTextLayout>) {
        let Some(free) = Rc::get_mut(&mut layout) else {
            return;
        };
        let mut text = free.take_text();
        if Arc::get_mut(&mut text).is_some() {
            self.retired_strings
                .borrow_mut()
                .retire_text(AnnotatedString::from(text));
        }
        self.retired.borrow_mut().retire(layout);
    }

    // A plain string of `text`, in the room of a retired one nothing holds.
    pub(crate) fn plain_text(&self, text: &str) -> AnnotatedString {
        self.retired_strings.borrow_mut().plain(text)
    }

    // `plain_text` of a string the caller gives up, which keeps its own room
    // when no retired one is free.
    pub(crate) fn plain_string(&self, text: String) -> AnnotatedString {
        self.retired_strings.borrow_mut().plain_owned(text)
    }

    // Shares short plain strings across initial text nodes that show equal text.
    pub(crate) fn plain_text_initial(&self, text: &str) -> AnnotatedString {
        self.plain_strings
            .borrow_mut()
            .intern(text, || self.plain_text(text))
    }

    pub(crate) fn plain_string_initial(&self, text: String) -> AnnotatedString {
        if !text.is_empty()
            && text.len() <= SHORT_PLAIN_MAX_BYTES
            && text.is_ascii()
            && !text.as_bytes().contains(&0)
        {
            return self.plain_text_initial(&text);
        }
        self.plain_string(text)
    }

    // `source` laid out in the allocation of a retired layout nothing holds
    // and in its lines' storage; `None` when no retired layout is free, or
    // `source` takes glyphs shaped before or sizes itself down.
    fn lay_out_retired(
        &self,
        source: &LayoutSource<'_>,
        frame: TextFrame,
        units: TextUnits,
    ) -> Option<Rc<PreparedTextLayout>> {
        let scales = frame.options.overflow.scale_down_min_font_size_sp();
        if source.shaped().is_some() || scales.is_some() {
            return None;
        }
        let mut spare = self
            .retired
            .borrow_mut()
            .take(|layout| Rc::get_mut(layout).is_some_and(|free| !free.layout.shares_lines()))?;
        let slot = Rc::get_mut(&mut spare)?;
        let style = source.shared_style();
        source.with_annotated(|text| {
            if text.multi_paragraph().is_some() {
                slot.layout = self.layout(text, &style, frame, (units, None));
            } else {
                self.with_input(text, &style, frame, units, |layouter, input, fonts| {
                    layouter.layout_into(input, fonts, &mut slot.layout);
                });
            }
            slot.retext(text, style, frame);
        });
        Some(spare)
    }

    // Lays `text` out in `style`, auto-sizing it when its options ask, with
    // the glyphs of `shaped` when given.
    fn lay_out(
        &self,
        text: &AnnotatedString,
        style: SharedTextStyle,
        frame: TextFrame,
        (units, shaped): (TextUnits, Option<&TextLayout>),
    ) -> PreparedTextLayout {
        let options = frame.options.normalized();
        let Some(min_font_size_sp) = options.overflow.scale_down_min_font_size_sp() else {
            let layout = self.layout(text, &style, frame, (units, shaped));
            return PreparedTextLayout::new(text, style, layout, frame);
        };
        self.lay_out_scaled_down(text, style, frame, (units, shaped), min_font_size_sp)
    }

    // Lays `text` out in `style` at the largest size from `min_font_size_sp`
    // up that fits `frame`. Out of line: its layouts stay off the stack of
    // the common layout, which shaping runs at the bottom of.
    #[inline(never)]
    fn lay_out_scaled_down(
        &self,
        text: &AnnotatedString,
        style: SharedTextStyle,
        frame: TextFrame,
        (units, shaped): (TextUnits, Option<&TextLayout>),
        min_font_size_sp: f32,
    ) -> PreparedTextLayout {
        let options = frame.options.normalized();
        let frame = TextFrame {
            options: TextLayoutOptions {
                overflow: TextOverflow::Clip,
                ..options
            },
            ..frame
        };
        let fits = |layout: &TextLayout| {
            !layout.did_overflow_height()
                && !layout.did_overflow_width()
                && layout.height() <= frame.max_height
        };
        let full = self.layout(text, &style, frame, (units, shaped));
        let base = style.resolve_font_size(DEFAULT_FONT_SIZE);
        let min_factor = (min_font_size_sp.min(base) / base).clamp(0.0, 1.0);
        let bounded = frame.max_width.is_finite() || frame.max_height.is_finite();
        if fits(&full) || !bounded || min_factor >= 1.0 {
            return PreparedTextLayout::new(text, style, full, frame);
        }
        // Each size takes the glyphs of the first: shaping is the same at
        // every size.
        let at = |factor: f32| {
            let units = TextUnits {
                factor: units.factor * factor,
                ..units
            };
            self.layout(text, &style, frame, (units, Some(&full)))
        };
        let (mut best, mut factor) = (at(min_factor), min_factor);
        if fits(&best) {
            let (mut low, mut high) = (min_factor, 1.0);
            for _ in 0..SCALE_DOWN_SEARCH_STEPS {
                let mid = (low + high) * 0.5;
                let candidate = at(mid);
                if fits(&candidate) {
                    low = mid;
                    (best, factor) = (candidate, mid);
                } else {
                    high = mid;
                }
            }
        }
        let (text, style) = scaled_drawing(text, &style, factor);
        PreparedTextLayout::new(&text, style, best, frame).scaled_by(factor)
    }

    // One layout of `text` in `style` in `frame`, with sizes in `units`, with
    // the glyphs of `shaped` when given.
    fn layout(
        &self,
        text: &AnnotatedString,
        style: &TextStyle,
        frame: TextFrame,
        (units, shaped): (TextUnits, Option<&TextLayout>),
    ) -> TextLayout {
        if let Some(paragraphs) = text.multi_paragraph() {
            return self.with_paragraphs((text, style), frame, units, |input, layouter, fonts| {
                paragraphs.layout(input, layouter, fonts)
            });
        }
        self.with_input(
            text,
            style,
            frame,
            units,
            |layouter, input, fonts| match shaped {
                Some(shaped) => layouter.relayout(input, fonts, shaped),
                None => layouter.layout(input, fonts),
            },
        )
    }

    // Runs `lay_out` on the layouter with the input of `text` in `style` in
    // `frame`, with sizes in `units`.
    fn with_input<R>(
        &self,
        text: &AnnotatedString,
        style: &TextStyle,
        frame: TextFrame,
        units: TextUnits,
        lay_out: impl FnOnce(&mut TextLayouter, &LayoutInput<'_>, &FontFamilyResolver) -> R,
    ) -> R {
        let paragraph = ParagraphSpans::new(text, style, units);
        let fonts = self.fonts.borrow();
        let spans = paragraph.spans(&fonts);
        let input = paragraph.input(
            (text.text(), style),
            &spans,
            frame,
            self.shared_lengths(style, frame, units),
        );
        lay_out(&mut self.layouter.borrow_mut(), &input, &fonts)
    }

    // Runs `lay_out` with the input of a text that has paragraph styles or
    // placeholders of its own, as `with_input` does for any other. Out of
    // line, as most text has none.
    #[inline(never)]
    fn with_paragraphs<R>(
        &self,
        (text, style): (&AnnotatedString, &TextStyle),
        frame: TextFrame,
        units: TextUnits,
        lay_out: impl FnOnce(&MultiParagraphInput<'_>, &mut TextLayouter, &FontFamilyResolver) -> R,
    ) -> R {
        let shared = self.shared_lengths(style, frame, units);
        let fonts = self.fonts.borrow();
        let input = MultiParagraphInput {
            text,
            style,
            paragraph: &|text, style, lay_out| {
                let paragraph = ParagraphSpans::new(text, style, units);
                let spans = paragraph.spans(&fonts);
                lay_out(&paragraph.input((text.text(), style), &spans, frame, shared));
            },
            sp: &|size| units.sp(size),
        };
        lay_out(&input, &mut self.layouter.borrow_mut(), &fonts)
    }

    // What the whole of a text in `style` with sizes in `units` lays out by in
    // `frame`, whatever its paragraphs' own styles say.
    fn shared_lengths(
        &self,
        style: &TextStyle,
        frame: TextFrame,
        units: TextUnits,
    ) -> SharedLengths {
        SharedLengths {
            still: self.static_advances.get(),
            min_height: self.min_lines_height(style, frame.options.min_lines, units),
        }
    }

    // The intrinsic widths of `text` in `style`, with sizes in `units`.
    fn intrinsics(
        &self,
        text: &AnnotatedString,
        style: &TextStyle,
        units: TextUnits,
    ) -> ParagraphIntrinsics {
        let key = TextKey::of(
            text,
            style.measurement_hash(),
            TextLayoutOptions::default(),
            units,
        );
        if let Some(key) = key
            && let Some(found) = self.intrinsics.borrow_mut().get(&key).copied()
        {
            return found;
        }
        let frame = TextFrame::unbounded(TextLayoutOptions::default());
        let found = if let Some(paragraphs) = text.multi_paragraph() {
            self.with_paragraphs((text, style), frame, units, |input, layouter, fonts| {
                paragraphs.intrinsics(input, layouter, fonts)
            })
        } else {
            self.with_input(text, style, frame, units, |layouter, input, fonts| {
                layouter.intrinsics(input, fonts)
            })
        };
        if let Some(key) = key {
            self.intrinsics.borrow_mut().push(key, found);
        }
        found
    }

    // The extent of `style`'s own font with sizes in `units`: its ascent,
    // descent and line gap in pixels. `None` with no font.
    fn extent(&self, style: &TextStyle, units: TextUnits) -> Option<FontExtent> {
        let span = &style.span_style;
        let size = units
            .density
            .font_scale_curve()
            .sp_to_dp(style.resolve_font_size(DEFAULT_FONT_SIZE))
            * units.factor;
        let fonts = self.fonts.borrow();
        let typeface = fonts.resolve(FontRequest {
            family: span.font_family.as_ref().unwrap_or(&FontFamily::Default),
            weight: span.font_weight.unwrap_or(FontWeight::NORMAL),
            style: span.font_style.unwrap_or(FontStyle::Normal),
        })?;
        let scale = size / f32::from(typeface.units_per_em());
        let metrics = typeface.line_metrics();
        Some(FontExtent::new(
            metrics.ascent * scale,
            -metrics.descent * scale,
            metrics.line_gap * scale,
        ))
    }

    // The box of a line of `style`'s own font with sizes in `units`, before
    // any text: its advance, baseline and edges. `None` with no font.
    fn line_box(&self, style: &TextStyle, units: TextUnits) -> Option<LineBox> {
        let extent = self.extent(style, units)?;
        let empty = AnnotatedString::from("");
        let paragraph = ParagraphSpans::new(&empty, style, units);
        let asked = paragraph.lengths.line_height.unwrap_or(f32::NAN);
        Some(paragraph_line_box(
            &style.paragraph_style,
            extent,
            asked,
            units.density.density(),
        ))
    }

    // The height of `min_lines` lines of `style`'s own font with sizes in
    // `units`, under which Compose never lays a text out. 0 for one line,
    // which every text has.
    fn min_lines_height(&self, style: &TextStyle, min_lines: usize, units: TextUnits) -> f32 {
        if min_lines <= 1 {
            return 0.0;
        }
        self.line_box(style, units)
            .map_or(0.0, |line| line.block_height(min_lines))
    }

    /// Starts a layout pass: the caches drop what recent passes did not use.
    pub(crate) fn begin_layout_pass(&self) {
        self.pass_owed.set(false);
        let headroom = crate::current_memory_headroom();
        // A tight heap keeps only what the last pass asked for.
        let idle_passes = match headroom {
            MemoryHeadroom::Ample => IDLE_PASSES,
            MemoryHeadroom::Tight => 1,
        };
        let mut aged = self.layouts.borrow_mut().begin_pass(idle_passes, headroom);
        for layout in aged.drain(..) {
            self.retire_evicted(layout);
        }
        self.layouts.borrow_mut().give_back(aged);
        self.intrinsics.borrow_mut().begin_pass(idle_passes, drop);
        self.retired.borrow_mut().begin_pass(idle_passes);
        self.retired_strings.borrow_mut().begin_pass(idle_passes);
        self.plain_strings.borrow_mut().begin_pass();
        self.layouter.borrow_mut().begin_pass(headroom);
    }

    // Drops the retired layouts and strings, the texts the cache waits to
    // see return and the layouter's glyph room a long text took: the texts
    // rest.
    pub(crate) fn trim(&self) {
        self.retired.borrow_mut().clear();
        self.retired_strings.borrow_mut().clear();
        self.plain_strings.borrow_mut().clear();
        self.layouts.borrow_mut().rest();
        let mut layouter = self.layouter.borrow_mut();
        layouter.set_memory_headroom(crate::current_memory_headroom());
        layouter.rest();
    }

    /// A frame starts: the first use of the service in it outside a layout
    /// pass begins a pass.
    pub(crate) fn owe_pass(&self) {
        self.pass_owed.set(true);
    }

    /// Begins the pass a frame owes, if no layout pass began one: what a
    /// frame that only draws measures then ages out as a layout pass's does.
    pub(crate) fn pay_owed_pass(&self) {
        if self.pass_owed.get() {
            self.begin_layout_pass();
        }
    }
}

// The fonts text lays out with before a renderer hands the app its own:
// none, and Cranpose Test Mono in tests.
fn default_fonts() -> FontFamilyResolver {
    #[cfg(any(test, feature = "test-helpers"))]
    {
        super::test_fonts()
    }
    #[cfg(not(any(test, feature = "test-helpers")))]
    {
        FontFamilyResolver::new([])
    }
}

// Text sizes at the host's density and font scale.
fn host_units() -> TextUnits {
    TextUnits {
        density: Density::from_host(),
        factor: 1.0,
    }
}

// Text sizes taken as stated, on the host's pixel grid: a draw scope's text
// style has its sizes resolved already.
fn resolved_units() -> TextUnits {
    TextUnits {
        density: Density::with_curve(Density::from_host().density(), FontScaleCurve::linear(1.0)),
        factor: 1.0,
    }
}

fn prepare_borrowed(
    text: &AnnotatedString,
    style: &TextStyle,
    frame: TextFrame,
    units: TextUnits,
) -> Rc<PreparedTextLayout> {
    crate::render_state::with_text_service(|service| {
        service.prepare(
            LayoutSource::Borrowed { text, style },
            frame,
            (units, CacheAdmission::First),
        )
    })
}

/// Lays text out with `fonts` in the active app context from now on. Panics
/// when no app context is active.
pub fn set_text_fonts(fonts: FontFamilyResolver) {
    let Some(context) = crate::render_state::current_app_context() else {
        panic!("set_text_fonts requires an active AppContext");
    };
    context.set_text_fonts(fonts);
}

/// Measures `text` in `style` with line breaks only at its line breaks, at
/// the system font scale.
pub fn measure_text(text: &AnnotatedString, style: &TextStyle) -> TextMetrics {
    prepare_borrowed(
        text,
        style,
        TextFrame::unbounded(TextLayoutOptions::default()),
        host_units(),
    )
    .metrics()
}

// `text` laid out in its style with lines ending only at its line breaks,
// the style's sizes taken as stated, not scaled by the system font scale, as
// a draw scope draws it: the cache keeps it while the last pass drew it,
// and longer once it comes back, so a number drawn anew each frame takes
// little room in it.
pub(crate) fn prepare_resolved(text: &SharedText<'_>) -> Rc<PreparedTextLayout> {
    crate::render_state::with_text_service(|service| {
        service.prepare(
            LayoutSource::Shared { text, shaped: None },
            TextFrame::unbounded(TextLayoutOptions::default()),
            (resolved_units(), CacheAdmission::Drawn),
        )
    })
}

/// Measures `text` wrapped to `max_width` under `options`. `None` and widths
/// that are not positive and finite mean no width limit.
pub fn measure_text_with_options(
    text: &AnnotatedString,
    style: &TextStyle,
    options: TextLayoutOptions,
    max_width: Option<f32>,
) -> TextMetrics {
    prepare_borrowed(
        text,
        style,
        TextFrame::up_to(max_width, options),
        host_units(),
    )
    .metrics()
}

/// Lays `text` out in `style` wrapped to `max_width` under `options`.
pub fn prepare_text_layout(
    text: &AnnotatedString,
    style: &TextStyle,
    options: TextLayoutOptions,
    max_width: Option<f32>,
) -> Rc<PreparedTextLayout> {
    prepare_borrowed(
        text,
        style,
        TextFrame::up_to(max_width, options),
        host_units(),
    )
}

// Lays out `text` in `style` between the widths of `frame`, sharing them,
// kept by the shared cache as `admission` says.
pub(crate) fn prepare_shared(
    text: &SharedText<'_>,
    frame: TextFrame,
    admission: CacheAdmission,
    shaped: Option<&TextLayout>,
) -> Rc<PreparedTextLayout> {
    crate::render_state::with_text_service_and_host_density(|service, (scale, curve)| {
        let units = TextUnits {
            density: Density::with_curve(scale, curve),
            factor: 1.0,
        };
        service.prepare(
            LayoutSource::Shared { text, shaped },
            frame,
            (units, admission),
        )
    })
}

/// The byte offset of the caret nearest to the point (`x`, `y`) of `text`
/// laid out in `style` with lines ending only at its line breaks, in logical
/// pixels from its top left corner.
pub fn get_offset_for_position(text: &AnnotatedString, style: &TextStyle, x: f32, y: f32) -> usize {
    prepare_borrowed(
        text,
        style,
        TextFrame::unbounded(TextLayoutOptions::default()),
        host_units(),
    )
    .layout
    .offset_for_position(x, y)
}

// The byte offset nearest `point` of `text` as a node's content of `size`
// draws it, in the content's coordinates.
pub(crate) fn offset_in_drawn_text(
    text: &AnnotatedString,
    style: &TextStyle,
    options: TextLayoutOptions,
    size: Size,
    point: Point,
) -> usize {
    prepare_borrowed(text, style, TextFrame::drawn(size, options), host_units())
        .layout
        .offset_for_position(point.x, point.y)
}

// Where each placeholder of `text` sits as a node's content of `size` draws
// the text, in the content's coordinates and in text order; `None` for one
// the line limit or an ellipsis cuts off: Compose's `placeholderRects`.
pub(crate) fn placeholder_rects(
    text: &AnnotatedString,
    style: &TextStyle,
    options: TextLayoutOptions,
    size: Size,
) -> Vec<Option<Rect>> {
    let units = host_units();
    let frame = TextFrame::drawn(size, options);
    let prepared = prepare_borrowed(text, style, frame, units);
    // The room of a text that shrank to fit shrank with it.
    let units = TextUnits {
        factor: units.factor * prepared.factor(),
        ..units
    };
    crate::render_state::with_text_service(|service| {
        service.with_paragraphs((text, style), frame, units, |input, _, _| {
            input.placeholder_rects(&prepared.layout)
        })
    })
}

/// The byte offset of the caret nearest to the point (`x`, `y`) of `text`
/// laid out in `style` and wrapped to `wrap_width`: the hit test of every
/// editable text's pointer path. `x` and `y` are in text space, padding and
/// scrolling taken off.
pub fn offset_for_position_wrapped(
    text: &str,
    style: &TextStyle,
    wrap_width: Option<f32>,
    x: f32,
    y: f32,
) -> usize {
    prepare_borrowed(
        &AnnotatedString::from(text),
        style,
        TextFrame::up_to(wrap_width, TextLayoutOptions::default()),
        host_units(),
    )
    .layout
    .offset_for_position(x, y)
}

/// The x of the caret at byte `offset` of `text` laid out in `style` with
/// lines ending only at its line breaks.
pub fn get_cursor_x_for_offset(text: &AnnotatedString, style: &TextStyle, offset: usize) -> f32 {
    prepare_borrowed(
        text,
        style,
        TextFrame::unbounded(TextLayoutOptions::default()),
        host_units(),
    )
    .layout
    .horizontal_position(offset, CaretDirection::Primary)
}

/// Lays `text` out in `style` with lines ending only at its line breaks.
pub fn layout_text(text: &AnnotatedString, style: &TextStyle) -> TextLayoutResult {
    prepare_borrowed(
        text,
        style,
        TextFrame::unbounded(TextLayoutOptions::default()),
        host_units(),
    )
    .result()
}

/// The byte range of each line of `text` laid out at `max_width` with
/// `options`, without its line break.
pub fn wrapped_line_ranges(
    text: &AnnotatedString,
    style: &TextStyle,
    options: TextLayoutOptions,
    max_width: Option<f32>,
) -> Vec<Range<usize>> {
    let prepared = prepare_borrowed(
        text,
        style,
        TextFrame::up_to(max_width, options),
        host_units(),
    );
    (0..prepared.layout.line_count())
        .map(|line| prepared.line_range(line))
        .collect()
}

/// The widest word of `text` in `style`: Compose's
/// `ParagraphIntrinsics.minIntrinsicWidth`.
pub(crate) fn min_intrinsic_text_width(text: &AnnotatedString, style: &TextStyle) -> f32 {
    crate::render_state::with_text_service(|service| service.intrinsics(text, style, host_units()))
        .min_intrinsic_width
}

/// The line box of `style`'s own font: its advance, its baseline and what a
/// paragraph gives back at its edges. `None` with no font.
pub fn text_line_box(style: &TextStyle) -> Option<LineBox> {
    crate::render_state::with_text_service(|service| service.line_box(style, host_units()))
}

/// Like [`text_line_box`] with `style`'s sizes taken as stated.
pub(crate) fn resolved_line_box(style: &TextStyle) -> Option<LineBox> {
    crate::render_state::current_app_context()?;
    crate::render_state::with_text_service(|service| service.line_box(style, resolved_units()))
}

/// Distance from the top of a `style` paragraph down to its first baseline.
/// `None` with no font.
pub fn first_baseline(style: &TextStyle) -> Option<f32> {
    text_line_box(style).map(LineBox::first_baseline)
}

/// The glyph box `(top_offset, height)` of a `style` line inside a line
/// `line_height` tall, where lines stack from the paragraph's top one advance
/// apart: the font's ascent and descent under the first line's baseline. The
/// whole line with no font.
pub fn glyph_line_box(style: &TextStyle, line_height: f32) -> (f32, f32) {
    let units = host_units();
    crate::render_state::with_text_service(|service| {
        let extent = service.extent(style, units)?;
        let line_box = service.line_box(style, units)?;
        Some((
            line_box.first_baseline() - extent.ascent,
            extent.ascent + extent.descent,
        ))
    })
    .map_or((0.0, line_height), |(top, height)| {
        (top.clamp(0.0, line_height), height.min(line_height))
    })
}

#[cfg(test)]
#[path = "tests/measure_tests.rs"]
mod tests;
