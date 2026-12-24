//! One wheel of the iOS pickers: a column of labels that turns by a drag or
//! a fling and rests with one label in the band at its middle.
//!
//! iOS draws the wheel twice. Rows outside the band sit on a cylinder seen
//! in perspective, in the label color faded toward the edges. Inside the
//! band the same rows lie flat in the full label color, so a row crossing the
//! band's edge changes there. Both layers turn together, one row pitch per row.

use std::{ops::Range, rc::Rc};

use cranpose_core::{DisposableEffect, derivedStateOf};
use cranpose_macros::composable;
use cranpose_ui::{
    LazyColumn, LazyColumnSpec, LazyItems, LazyListScope, LazyListState, Modifier, PaddingValues,
    ProgressBarRangeInfo, SemanticsSetProgress, SettlePolicy,
    text::{AnnotatedString, TextUnit, measure_text},
    widgets::{Box, BoxSpec},
};
use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, DrawScope, DrawTextStyle, FontWeight, Point, Rect, Size, TextAlign,
    TextVerticalAlign,
};

use crate::theme::{liquid_colors, liquid_typography};

// The iOS 27.2 wheel, measured on the simulator at 3x: rows on a cylinder of
// radius 93 seen from 1340 points, in a frame 216 points tall. The labels are 21
// points. Outside the band they have the label color at 36%, which falls to
// nothing between 50 and 108 points from the middle.
const FRAME: f32 = 216.0;
const RADIUS: f32 = 93.0;
const CAMERA: f32 = 1340.0;
const LABEL_SIZE: f32 = 21.0;
const OUTER_ALPHA: f32 = 0.357;
const FADE_START: f32 = 50.0;
const FADE_END: f32 = 108.0;
// How far the labels stand above the place that their line box has when it is
// centered on its row.
const LABEL_LIFT: f32 = 0.43;
// The band behind the lens is a capsule 9 points in from the picker's sides, in
// the quaternary fill.
const BAND_INSET: f32 = 9.0;

// The two wheels of iOS. The rows inside the lens in the middle lie flat.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum WheelStyle {
    // SwiftUI's `Picker`: the labels are as large in the lens as outside it.
    Picker,
    // The wheels of a time picker, whose lens enlarges its labels.
    Time,
}

impl WheelStyle {
    // From one row to the next on the cylinder.
    fn row(self) -> f32 {
        match self {
            Self::Picker => 30.6,
            Self::Time => 32.0,
        }
    }

    fn lens_height(self) -> f32 {
        match self {
            Self::Picker => 32.0,
            Self::Time => 34.0,
        }
    }

    fn lens_label_size(self) -> f32 {
        match self {
            Self::Picker => LABEL_SIZE,
            Self::Time => 23.5,
        }
    }

    fn lens_label_lift(self) -> f32 {
        match self {
            Self::Picker => LABEL_LIFT,
            Self::Time => 1.0,
        }
    }

    // The flat list's padding above its first row and below its last, so
    // either can rest in the middle and its neighbours fill the rest.
    fn end_padding(self) -> f32 {
        (FRAME - self.row()) * 0.5
    }
}

// Where a row `offset` points below the middle of the flat list lands on the
// cylinder: its middle, how much it shrinks across and down, and its alpha.
#[derive(Clone, Copy)]
struct Projection {
    center: f32,
    scale_x: f32,
    scale_y: f32,
    alpha: f32,
}

fn project(offset: f32) -> Option<Projection> {
    let angle = offset / RADIUS;
    if angle.abs() >= std::f32::consts::FRAC_PI_2 {
        return None;
    }
    let (sin, cos) = angle.sin_cos();
    let perspective = CAMERA / (CAMERA + RADIUS * (1.0 - cos));
    let center = RADIUS * sin * perspective;
    let fade = ((FADE_END - center.abs()) / (FADE_END - FADE_START)).clamp(0.0, 1.0);
    Some(Projection {
        center,
        scale_x: perspective,
        scale_y: cos * perspective,
        alpha: OUTER_ALPHA * fade,
    })
}

// Draws the band in `fill` across a picker of the scope's size, behind the lens
// of its wheels.
pub(super) fn draw_band(scope: &mut dyn DrawScope, style: WheelStyle, fill: Color) {
    let size = scope.size();
    let height = style.lens_height();
    scope.draw_round_rect_at(
        Rect {
            x: BAND_INSET,
            y: (size.height - height) * 0.5,
            width: (size.width - 2.0 * BAND_INSET).max(0.0),
            height,
        },
        Brush::solid(fill),
        CornerRadii::uniform(height * 0.5),
    );
}

// The height of a picker: the height of its wheels.
pub(super) const PICKER_HEIGHT: f32 = FRAME;

// Where a wheel's labels sit across it.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum WheelAlign {
    // Centered on the wheel.
    Center,
    // Left-aligned, starting `outer` points from the wheel's left edge above and
    // below the lens and `lens` points from it inside the lens.
    Start { outer: f32, lens: f32 },
    // Right-aligned, ending `outer` points from the wheel's left edge above
    // and below the lens and `lens` points from it inside the lens.
    End { outer: f32, lens: f32 },
}

impl WheelAlign {
    fn text_align(self) -> TextAlign {
        match self {
            Self::Center => TextAlign::Center,
            Self::Start { .. } => TextAlign::Left,
            Self::End { .. } => TextAlign::Right,
        }
    }

    // The span of the outer labels' box in a wheel `width` wide.
    fn outer_span(self, width: f32) -> Range<f32> {
        match self {
            Self::Center => 0.0..width,
            Self::Start { outer, .. } => outer..width,
            Self::End { outer, .. } => 0.0..outer,
        }
    }

    // The span of the lens labels' box in a wheel `width` wide.
    fn lens_span(self, width: f32) -> Range<f32> {
        match self {
            Self::Center => 0.0..width,
            Self::Start { lens, .. } => lens..width,
            Self::End { lens, .. } => 0.0..lens,
        }
    }
}

// How wide the widest of `labels` is inside the lens of a wheel of `style`.
pub(super) fn lens_label_width(labels: &[String], style: WheelStyle) -> f32 {
    let mut text = liquid_typography().body;
    text.span_style.font_size = TextUnit::Sp(style.lens_label_size());
    labels
        .iter()
        .map(|label| measure_text(&AnnotatedString::from(label.as_str()), &text).width)
        .fold(0.0, f32::max)
}

// The wheel's text at `size` points, centered on its row and aligned across
// it by `align`.
fn wheel_text(size: f32, align: TextAlign) -> DrawTextStyle {
    // The body weight, which bold text raises.
    let weight = liquid_typography()
        .body
        .span_style
        .font_weight
        .map_or(FontWeight::NORMAL, |weight| FontWeight(weight.0));
    DrawTextStyle {
        font_weight: weight,
        align,
        vertical_align: TextVerticalAlign::Center,
        ..DrawTextStyle::new(size)
    }
}

// The rows of a wheel. An endless wheel goes through its values again and again.
#[derive(Clone, Copy, PartialEq)]
pub(super) struct WheelTurns {
    values: usize,
    turns: usize,
}

// A list cannot be endless. A finger needs many flings to the end of this one.
const ENDLESS_TURNS: usize = 200;

impl WheelTurns {
    pub(super) const fn once(values: usize) -> Self {
        Self { values, turns: 1 }
    }

    pub(super) const fn endless(values: usize) -> Self {
        Self {
            values,
            turns: ENDLESS_TURNS,
        }
    }

    pub(super) fn values(self) -> usize {
        self.values
    }

    fn rows(self) -> usize {
        self.values * self.turns
    }

    fn value_of(self, row: usize) -> usize {
        row % self.values.max(1)
    }

    // The row where a wheel that shows `value` first rests, amid its turns.
    pub(super) fn row(self, value: usize) -> usize {
        self.turns / 2 * self.values + value.min(self.values.saturating_sub(1))
    }

    fn middle_row(self, list: LazyListState, style: WheelStyle) -> usize {
        let index = list.first_visible_item_index();
        let past_half = list.first_visible_item_scroll_offset() > style.row() / 2.0;
        (index + usize::from(past_half)).min(self.rows().saturating_sub(1))
    }

    // How many whole turns lie before the row in the middle.
    pub(super) fn turn(self, list: LazyListState, style: WheelStyle) -> usize {
        self.middle_row(list, style) / self.values.max(1)
    }

    // The value on which the wheel rests: the one in its middle.
    pub(super) fn value(self, list: LazyListState, style: WheelStyle) -> usize {
        self.value_of(self.middle_row(list, style))
    }

    // Puts `value` in the middle of the wheel, within the turn that shows.
    pub(super) fn turn_to(self, list: LazyListState, style: WheelStyle, value: usize) {
        let middle = self.middle_row(list, style);
        let row = middle - self.value_of(middle) + value.min(self.values.saturating_sub(1));
        list.scroll_to_item(row, 0.0);
    }
}

// The labels of a wheel, compared by identity, and how often they repeat.
#[derive(Clone)]
pub(super) struct WheelRows {
    pub(super) labels: Rc<[String]>,
    pub(super) turns: WheelTurns,
}

impl PartialEq for WheelRows {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.labels, &other.labels) && self.turns == other.turns
    }
}

// One wheel, as wide as `modifier` makes it. The picker that holds it draws
// the band. A flat list of empty rows takes the drags and flings; the wheel
// draws every label itself, so a turn repaints the wheel and composes
// nothing.
#[composable]
pub(super) fn Wheel(
    modifier: Modifier,
    list: LazyListState,
    rows: WheelRows,
    name: Option<String>,
    style: WheelStyle,
    align: WheelAlign,
) {
    DisposableEffect((), move |scope| {
        // A release rests on the row nearest to where it would stop.
        list.set_settle_policy(Some(SettlePolicy::new(move |proposed, _velocity| {
            (proposed / style.row()).round() * style.row()
        })));
        scope.on_dispose(move || list.set_settle_policy(None))
    });
    let turns = rows.turns;
    // Composition reads the value only as it changes rows, never per frame.
    let value = derivedStateOf(move || turns.value(list, style)).get();
    let current = rows.labels.get(value).cloned().unwrap_or_default();
    let color = liquid_colors().label;
    let semantics = move |config: &mut cranpose_ui::SemanticsConfiguration| {
        config.content_description.clone_from(&name);
        config.state_description = Some(current.clone());
        config.progress = Some(ProgressBarRangeInfo::new(
            value as f32,
            0.0,
            turns.values.saturating_sub(1) as f32,
            turns.values.saturating_sub(2) as u32,
        ));
        config.set_progress = Some(SemanticsSetProgress::new(move |next: f32| {
            turns.turn_to(list, style, next.round().max(0.0) as usize);
            true
        }));
    };
    let text = WheelText {
        outer: wheel_text(LABEL_SIZE, align.text_align()),
        lens: wheel_text(style.lens_label_size(), align.text_align()),
        style,
        align,
    };
    Box(
        modifier
            .height(FRAME)
            .clip_to_bounds()
            .draw_behind(move |scope| draw_wheel(scope, list, &rows, color, &text))
            .value_picker()
            .semantics(semantics),
        BoxSpec::default(),
        move || {
            LazyColumn(
                Modifier::empty().fill_max_size(),
                list,
                LazyColumnSpec::default()
                    .content_padding(PaddingValues::symmetric(0.0, style.end_padding())),
                move |scope| {
                    scope.items(LazyItems::new(turns.rows()), move |_| {
                        Box(
                            Modifier::empty().fill_max_width().height(style.row()),
                            BoxSpec::default(),
                            || {},
                        );
                    });
                },
            );
        },
    );
}

// Rows that can show on each side of the middle: those within a quarter turn
// of the cylinder, 93 * pi / 2 points of the flat list.
const REACH: usize = 5;

// The wheel's two text styles and where its labels sit.
struct WheelText {
    outer: DrawTextStyle,
    lens: DrawTextStyle,
    style: WheelStyle,
    align: WheelAlign,
}

// Draws the labels: on the cylinder above and below the lens, flat inside it.
fn draw_wheel(
    scope: &mut dyn DrawScope,
    list: LazyListState,
    rows: &WheelRows,
    color: Color,
    text: &WheelText,
) {
    let size = scope.size();
    let (outer_span, lens_span) = (
        text.align.outer_span(size.width),
        text.align.lens_span(size.width),
    );
    let middle = size.height * 0.5;
    let first = list.first_visible_item_index();
    let scrolled = list.first_visible_item_scroll_offset();
    // How far a row sits below the middle, in points of the flat list. The
    // row resting in the middle is the list's first visible row.
    let offset = |row: usize| (row as f32 - first as f32) * text.style.row() - scrolled;
    let near = |reach: usize| {
        let WheelRows { labels, turns } = rows;
        let end = (first + reach + 1).min(turns.rows());
        (first.saturating_sub(reach)..end).map(|row| (row, &labels[turns.value_of(row)]))
    };
    let lens_half = text.style.lens_height() * 0.5;
    let lens_top = middle - lens_half;
    let lens_bottom = middle + lens_half;
    for clip in [
        Rect::from_origin_size(Point::new(0.0, 0.0), Size::new(size.width, lens_top)),
        Rect::from_origin_size(
            Point::new(0.0, lens_bottom),
            Size::new(size.width, size.height - lens_bottom),
        ),
    ] {
        scope.clip_rect(clip, &mut |scope| {
            for (row, label) in near(REACH) {
                let Some(projection) = project(offset(row)) else {
                    continue;
                };
                let center = Point::new(size.width * 0.5, middle + projection.center - LABEL_LIFT);
                let brush = Brush::solid(color.with_alpha(color.a() * projection.alpha));
                scope.scale(
                    projection.scale_x,
                    projection.scale_y,
                    center,
                    &mut |scope| {
                        draw_row(
                            scope,
                            outer_span.clone(),
                            center.y,
                            brush.clone(),
                            label,
                            &text.outer,
                        );
                    },
                );
            }
        });
    }
    let lens_rect = Rect::from_origin_size(
        Point::new(0.0, lens_top),
        Size::new(size.width, lens_bottom - lens_top),
    );
    let lens_lift = text.style.lens_label_lift();
    scope.clip_rect(lens_rect, &mut |scope| {
        for (row, label) in near(1) {
            draw_row(
                scope,
                lens_span.clone(),
                middle + offset(row) - lens_lift,
                Brush::solid(color),
                label,
                &text.lens,
            );
        }
    });
}

// Draws one label centered on `middle` in the box that spans `across`.
fn draw_row(
    scope: &mut dyn DrawScope,
    across: Range<f32>,
    middle: f32,
    brush: Brush,
    label: &str,
    style: &DrawTextStyle,
) {
    scope.draw_text_at(
        Rect::from_origin_size(
            Point::new(across.start, middle - FRAME * 0.5),
            Size::new(across.end - across.start, FRAME),
        ),
        brush,
        label,
        style,
    );
}
