use std::{cell::OnceCell, ops::Range, rc::Rc, sync::Arc};

use cranpose_text::{TextLayout, TextLayoutBody};
use cranpose_ui_graphics::{Size, TextLayoutHandle};

use super::{
    AnnotatedString, RenderString, SharedTextStyle, TextAlign, TextLayoutOptions, TextOverflow,
    measure::TextMetrics, text_frame::TextFrame,
};
use crate::text_layout_result::TextLayoutResult;

const OVERFLOW_CLIP: u8 = 0;
const OVERFLOW_ELLIPSIS: u8 = 1;
const OVERFLOW_VISIBLE: u8 = 2;
const OVERFLOW_START_ELLIPSIS: u8 = 3;
const OVERFLOW_MIDDLE_ELLIPSIS: u8 = 4;
const OVERFLOW_CUSTOM: u8 = 5;

#[derive(Clone, Debug, Default)]
struct PreparedTextRare {
    custom_overflow: Option<(TextOverflow, f32)>,
    // What the sizes of a text that shrank to fit are multiplied by.
    factor: Option<f32>,
    layout_handle: OnceCell<TextLayoutHandle>,
}

fn pack_overflow(overflow: TextOverflow, max_height: f32) -> (u8, OnceCell<Box<PreparedTextRare>>) {
    if max_height.to_bits() == f32::INFINITY.to_bits() {
        let kind = match overflow {
            TextOverflow::Clip => Some(OVERFLOW_CLIP),
            TextOverflow::Ellipsis => Some(OVERFLOW_ELLIPSIS),
            TextOverflow::Visible => Some(OVERFLOW_VISIBLE),
            TextOverflow::StartEllipsis => Some(OVERFLOW_START_ELLIPSIS),
            TextOverflow::MiddleEllipsis => Some(OVERFLOW_MIDDLE_ELLIPSIS),
            TextOverflow::ScaleDown { .. } => None,
        };
        if let Some(kind) = kind {
            return (kind, OnceCell::new());
        }
    }
    let rare = OnceCell::from(Box::new(PreparedTextRare {
        custom_overflow: Some((overflow, max_height)),
        ..PreparedTextRare::default()
    }));
    (OVERFLOW_CUSTOM, rare)
}

/// A text laid out between two widths: its glyphs and lines, which every
/// query, measurement and renderer reads, and the size it measures.
#[derive(Clone, Debug)]
pub struct PreparedTextLayout {
    /// The text that was laid out, with its spans, shared with the text it
    /// came from.
    pub text: Arc<RenderString>,
    /// The style the text draws in, shared with every render node drawn
    /// from this layout.
    pub visual_style: SharedTextStyle,
    /// The lines and glyphs.
    pub layout: TextLayout,
    // Rare cold state: custom overflow (`ScaleDown` / finite `max_height`) and
    // draw-scope `TextLayoutHandle`. Unallocated for standard texts.
    rare: OnceCell<Box<PreparedTextRare>>,
    // The widest the text could be, and the fewest lines its height covers,
    // which its metrics follow from with its layout.
    max_width: f32,
    min_lines: u16,
    overflow_kind: u8,
}

const _: () = assert!(
    size_of::<PreparedTextLayout>() <= 56,
    "PreparedTextLayout stays at most 56 B"
);

impl PreparedTextLayout {
    // The prepared layout of `text` in `style` laid out as `layout` in
    // `frame`.
    pub(super) fn new(
        text: &AnnotatedString,
        style: SharedTextStyle,
        layout: TextLayout,
        frame: TextFrame,
    ) -> Self {
        let options = frame.options.normalized();
        let (overflow_kind, rare) = pack_overflow(options.overflow, frame.max_height);
        Self {
            max_width: frame.max_width,
            min_lines: u16::try_from(options.min_lines).unwrap_or(u16::MAX),
            overflow_kind,
            rare,
            text: Arc::clone(text.render_string()),
            visual_style: style,
            layout,
        }
    }

    // Materializes a `PreparedTextLayout` from a compact `TextLayoutBody` on
    // demand (for callers that ask for `Rc<PreparedTextLayout>` directly).
    pub(crate) fn from_compact(
        text: Arc<RenderString>,
        visual_style: SharedTextStyle,
        body: &TextLayoutBody,
        widths: (f32, f32),
        options: TextLayoutOptions,
    ) -> Self {
        let options = options.normalized();
        let (overflow_kind, rare) = pack_overflow(options.overflow, f32::INFINITY);
        Self {
            max_width: widths.1,
            min_lines: u16::try_from(options.min_lines).unwrap_or(u16::MAX),
            overflow_kind,
            rare,
            text,
            visual_style,
            layout: body.to_layout(widths),
        }
    }

    // This layout, whose sizes are `factor` of what its text asks for.
    pub(super) fn scaled_by(mut self, factor: f32) -> Self {
        let mut rare = self.rare.take().unwrap_or_default();
        rare.factor = Some(factor);
        self.rare = OnceCell::from(rare);
        self
    }

    // What the sizes that the text asks for are multiplied by.
    pub(super) fn factor(&self) -> f32 {
        let rare = self.rare.get();
        rare.and_then(|rare| rare.factor).unwrap_or(1.0)
    }

    // Takes `text` in `style`, which its layout holds laid out already, in
    // place of what it held.
    pub(super) fn retext(
        &mut self,
        text: &AnnotatedString,
        style: SharedTextStyle,
        frame: TextFrame,
    ) {
        let options = frame.options.normalized();
        let (overflow_kind, rare) = pack_overflow(options.overflow, frame.max_height);
        self.max_width = frame.max_width;
        self.min_lines = u16::try_from(options.min_lines).unwrap_or(u16::MAX);
        self.overflow_kind = overflow_kind;
        self.rare = rare;
        self.text = Arc::clone(text.render_string());
        self.visual_style = style;
    }

    // Lets go of what a layout keeps of the text it shows, as it waits for
    // another: its draw scope handle, which shares its lines, and its string,
    // which it returns.
    pub(super) fn take_text(&mut self) -> Arc<RenderString> {
        if let Some(rare) = self.rare.get_mut() {
            if rare.custom_overflow.is_none() {
                self.rare = OnceCell::new();
            } else {
                rare.layout_handle = OnceCell::new();
            }
        }
        std::mem::replace(
            &mut self.text,
            Arc::clone(AnnotatedString::default().render_string()),
        )
    }

    #[inline]
    pub(crate) fn max_width(&self) -> f32 {
        self.max_width
    }

    /// The overflow handling this layout was prepared with.
    #[inline]
    pub fn overflow(&self) -> TextOverflow {
        match self.overflow_kind {
            OVERFLOW_CLIP => TextOverflow::Clip,
            OVERFLOW_ELLIPSIS => TextOverflow::Ellipsis,
            OVERFLOW_VISIBLE => TextOverflow::Visible,
            OVERFLOW_START_ELLIPSIS => TextOverflow::StartEllipsis,
            OVERFLOW_MIDDLE_ELLIPSIS => TextOverflow::MiddleEllipsis,
            _ => self
                .rare
                .get()
                .and_then(|rare| rare.custom_overflow)
                .map_or(TextOverflow::Clip, |custom| custom.0),
        }
    }

    /// The paragraph's width, within the widths it was laid out between, and
    /// the height of all its lines together.
    pub fn size(&self) -> Size {
        Size::new(
            self.layout.width().min(self.max_width),
            self.layout.height(),
        )
    }

    // The size of the text laid out between `widths`, at which the layout
    // breaks into the same lines.
    pub(crate) fn size_between(&self, (min_width, max_width): (f32, f32)) -> Size {
        Size::new(
            self.layout
                .width_between(min_width, max_width)
                .min(max_width),
            self.layout.height(),
        )
    }

    // The height the layout was fitted in, which a text that scales down
    // depends on: no limit for any other.
    #[inline]
    pub(crate) fn fitted_height(&self) -> f32 {
        if self.overflow_kind != OVERFLOW_CUSTOM {
            return f32::INFINITY;
        }
        self.rare
            .get()
            .and_then(|rare| rare.custom_overflow)
            .map_or(f32::INFINITY, |custom| custom.1)
    }

    // Whether the layout was fitted in `max_height`.
    #[inline]
    pub(crate) fn fitted_in(&self, max_height: f32) -> bool {
        self.fitted_height().to_bits() == max_height.to_bits()
    }

    // Whether the layout breaks into the same lines in `frame`: between its
    // widths, fitted in its height.
    pub(crate) fn holds(&self, frame: TextFrame) -> bool {
        self.fitted_in(frame.max_height) && self.layout.holds(frame.min_width, frame.max_width)
    }

    // The max widths at which the text laid out from `min_width` gives this
    // layout again: its lines, its width and its size the same.
    pub(crate) fn max_widths_kept(&self, min_width: f32) -> cranpose_ui_layout::BoundRange {
        let width = self.layout.width();
        // A paragraph wider than its max measures as the max, which moves
        // with it.
        if self.max_width < width {
            return cranpose_ui_layout::BoundRange::exactly(self.max_width);
        }
        let (low, high) = self.layout.max_widths_kept(min_width);
        cranpose_ui_layout::BoundRange {
            low: low.max(width),
            high,
        }
    }

    /// Size and line count.
    pub fn metrics(&self) -> TextMetrics {
        let layout = &self.layout;
        let size = self.size();
        TextMetrics {
            width: size.width,
            height: size.height,
            line_height: layout.line_advance(),
            line_count: layout.line_count().max(usize::from(self.min_lines)),
        }
    }

    // The byte range of `line` without its line break.
    pub(crate) fn line_range(&self, line: usize) -> Range<usize> {
        let (start, end) = (self.layout.line_start(line), self.layout.line_end(line));
        let text = self.text.text().get(start..end).unwrap_or_default();
        let without_break = text.trim_end_matches(['\n', '\r', '\u{2028}', '\u{2029}']);
        start..start + without_break.len()
    }

    /// The first and last baselines.
    pub fn alignment_lines(&self) -> cranpose_ui_layout::AlignmentLines {
        let (first, last) = self.layout.baselines();
        cranpose_ui_layout::AlignmentLines::new(Some(first), Some(last))
    }

    /// True when the text did not fit: it had more lines than the line limit,
    /// or was wider than the widest it could be.
    pub fn did_overflow(&self) -> bool {
        self.layout.did_overflow_height() || self.layout.did_overflow_width()
    }

    // The layout as a draw scope carries it to a renderer, made once for
    // every frame that draws the same text.
    pub(crate) fn layout_handle(&self) -> TextLayoutHandle {
        let rare = self
            .rare
            .get_or_init(|| Box::new(PreparedTextRare::default()));
        rare.layout_handle
            .get_or_init(|| TextLayoutHandle::from(Arc::new(self.layout.clone())))
            .clone()
    }

    // This layout at `widths`, at which it breaks into the same lines: itself
    // when its width there is its own, else a copy whose lines `align` places
    // across that width.
    pub(crate) fn at_widths(
        self: &Rc<Self>,
        widths: (f32, f32),
        align: TextAlign,
        spare: Option<Rc<Self>>,
    ) -> Rc<Self> {
        let width = self.layout.width_between(widths.0, widths.1);
        if width.to_bits() == self.layout.width().to_bits() {
            return Rc::clone(self);
        }
        self.aligned_at(widths, align, spare)
    }

    // The copy `at_widths` makes. Out of line: the copy costs more than the
    // call, and a layout held at its own width takes none.
    #[inline(never)]
    fn aligned_at(
        self: &Rc<Self>,
        widths: (f32, f32),
        align: TextAlign,
        spare: Option<Rc<Self>>,
    ) -> Rc<Self> {
        let rare = self
            .rare
            .get()
            .filter(|rare| rare.custom_overflow.is_some() || rare.factor.is_some())
            .map_or_else(OnceCell::new, |rare| {
                OnceCell::from(Box::new(PreparedTextRare {
                    custom_overflow: rare.custom_overflow,
                    factor: rare.factor,
                    layout_handle: OnceCell::new(),
                }))
            });
        let mut aligned = Self {
            text: Arc::clone(&self.text),
            visual_style: self.visual_style.clone(),
            layout: self.layout.clone(),
            rare,
            max_width: self.max_width,
            min_lines: self.min_lines,
            overflow_kind: self.overflow_kind,
        };
        aligned.realign(widths, align);
        if let Some(mut spare) = spare
            && let Some(slot) = Rc::get_mut(&mut spare)
        {
            *slot = aligned;
            return spare;
        }
        Rc::new(aligned)
    }

    // Places the lines across `(min_width, max_width)`, at which the layout
    // breaks into the same lines, as `align` says.
    pub(crate) fn realign(&mut self, (min_width, max_width): (f32, f32), align: TextAlign) {
        self.layout.align(min_width, max_width, align);
        self.max_width = max_width;
        if let Some(rare) = self.rare.get_mut() {
            rare.layout_handle = OnceCell::new();
        }
    }

    // `realign` when the layout breaks into the same lines between
    // `(min_width, max_width)`; `false`, leaving it as it was, when not.
    pub(crate) fn try_realign(
        &mut self,
        (min_width, max_width): (f32, f32),
        align: TextAlign,
    ) -> bool {
        let held = self.layout.try_align(min_width, max_width, align);
        if held {
            self.max_width = max_width;
            if let Some(rare) = self.rare.get_mut() {
                rare.layout_handle = OnceCell::new();
            }
        }
        held
    }

    /// The display text as a renderer draws it: the text's own content, so
    /// every frame and scene rebuild drawing this layout hands over the same
    /// allocation.
    pub fn render_text(&self) -> Arc<RenderString> {
        Arc::clone(&self.text)
    }

    /// The layout's queries, as Compose's `TextLayoutResult` gives them.
    pub fn result(&self) -> TextLayoutResult {
        TextLayoutResult::new(self.layout.clone())
    }
}

impl PartialEq for PreparedTextLayout {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
            && self.visual_style == other.visual_style
            && self.metrics() == other.metrics()
            && self.alignment_lines() == other.alignment_lines()
            && self.did_overflow() == other.did_overflow()
    }
}
