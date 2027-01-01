use std::ops::Range;

use cranpose_text::CaretDirection;
use cranpose_ui_graphics::{Point, Rect, Size};

use super::{
    AnnotatedString, LineBox,
    layout_input::TextUnits,
    layout_options::TextLayoutOptions,
    measure::{host_units, prepare_borrowed, resolved_units},
    style::TextStyle,
    text_frame::TextFrame,
};
use crate::text_layout_result::TextLayoutResult;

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

// The widest word of `text` in `style`: Compose's
// `ParagraphIntrinsics.minIntrinsicWidth`.
pub(crate) fn min_intrinsic_text_width(text: &AnnotatedString, style: &TextStyle) -> f32 {
    crate::render_state::with_text_service(|service| service.intrinsics(text, style, host_units()))
        .min_intrinsic_width
}

/// The line box of `style`'s own font: its advance, its baseline and what a
/// paragraph gives back at its edges. `None` with no font.
pub fn text_line_box(style: &TextStyle) -> Option<LineBox> {
    crate::render_state::with_text_service(|service| service.line_box(style, host_units()))
}

// Like `text_line_box` with `style`'s sizes taken as stated.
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
