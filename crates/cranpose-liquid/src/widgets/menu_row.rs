use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_foundation::PointerId;
use cranpose_ui::{
    Modifier, PointerEventKind, PointerInputScope, SemanticsSpec, SemanticsWidgetRole,
    text::{FontWeight, SpanStyle, TextStyle, TextUnit},
    widgets::{Box, BoxSpec, Column, ColumnSpec, Row, RowSpec, Text},
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, Rect};
use cranpose_ui_layout::VerticalAlignment;

use super::{menu::LiquidMenuItem, menu_gesture::LiquidMenuGesture};
use crate::theme::{LiquidColors, LiquidTypography};

pub(super) const ROW_PADDING_X: f32 = 28.0;
const ROW_PADDING_Y: f32 = 9.0;
const CHIP_INSET_X: f32 = 10.0;
const CHECK_COLUMN: f32 = 24.0;
const ICON_SIZE: f32 = 24.0;
const ICON_GAP: f32 = 12.0;

pub(super) fn menu_header_row(item: &LiquidMenuItem, rows: &MenuRows) {
    let MenuRows {
        ref typography,
        has_checks,
        colors,
        ..
    } = *rows;
    let label = item.label.clone();
    let style = TextStyle {
        span_style: SpanStyle {
            color: Some(colors.secondary_label),
            font_size: TextUnit::Sp(13.0),
            ..typography.footnote.span_style.clone()
        },
        ..typography.footnote.clone()
    };
    let indent = ROW_PADDING_X + if has_checks { CHECK_COLUMN } else { 0.0 };
    let row = Modifier::empty()
        .fill_max_width()
        .padding_each(indent, 12.0, ROW_PADDING_X, 11.0);
    Row(row, RowSpec::default(), move || {
        Text(label.clone(), Modifier::empty(), style.clone());
    });
}

// What a screen reader reads for a menu row: its label, that it can be
// pressed or is disabled, and whether it is the picked one when the menu
// carries checks. Without the last part a reader hears no difference between
// the picked row and the rest, because the check mark beside it is drawn, not
// spoken.
fn menu_row_semantics(item: &LiquidMenuItem, has_checks: bool) -> SemanticsSpec {
    let mut spec = SemanticsSpec::new()
        .content_description(item.label.clone())
        .role(SemanticsWidgetRole::MenuItem);
    if item.enabled {
        spec = spec.clickable();
    }
    spec.enabled = item.enabled;
    match has_checks {
        true => spec.toggled(item.checked),
        false => spec,
    }
}

// Feeds the menu's gesture with a pointer that goes down on a row. It slides
// over the other rows as the pointer that opened the menu does. A pointer
// that is up hovers over the row, `choice` when it can be chosen.
async fn follow_row_pointer(
    scope: PointerInputScope,
    choice: Option<usize>,
    gesture: LiquidMenuGesture,
    hovered: MutableState<Option<usize>>,
) {
    scope
        .await_pointer_event_scope(|events| async move {
            let mut holder = Option::<PointerId>::None;
            loop {
                let event = events.await_pointer_event().await;
                match event.kind {
                    PointerEventKind::Down if holder.is_none() => {
                        holder = Some(event.id);
                        hovered.set(None);
                        gesture.press_row(choice, event.global_position);
                    }
                    PointerEventKind::Move if holder == Some(event.id) => {
                        gesture.move_to(event.global_position);
                    }
                    PointerEventKind::Up if holder == Some(event.id) => {
                        holder = None;
                        gesture.release(event.global_position);
                    }
                    PointerEventKind::Cancel if holder == Some(event.id) => {
                        holder = None;
                        gesture.cancel();
                    }
                    PointerEventKind::Enter | PointerEventKind::Move if holder.is_none() => {
                        hovered.set(choice);
                        continue;
                    }
                    PointerEventKind::Exit if hovered.get() == choice => {
                        hovered.set(None);
                        continue;
                    }
                    _ => continue,
                }
                event.consume();
            }
        })
        .await;
}

// What every row of an open menu shares: its look, the row the pointer or
// a gesture is over, and what choosing a row does.
pub(super) struct MenuRows {
    pub(super) typography: LiquidTypography,
    pub(super) has_checks: bool,
    pub(super) colors: LiquidColors,
    pub(super) hovered: MutableState<Option<usize>>,
    pub(super) gesture: LiquidMenuGesture,
    pub(super) gesture_hover: Option<usize>,
}

// Native adds 57% of the dark menu's face to the ink of a destructive label.
// This is its ink over the face that a black page gives.
fn destructive_label(colors: &LiquidColors) -> Color {
    let ink = colors.destructive;
    if !colors.is_dark {
        return ink;
    }
    let lift = 0.57 * 0.126;
    Color(
        (ink.r() + lift).min(1.0),
        (ink.g() + lift).min(1.0),
        (ink.b() + lift).min(1.0),
        ink.a(),
    )
}

pub(super) fn menu_item_row(
    index: usize,
    item: &LiquidMenuItem,
    rows: &MenuRows,
    expanded_header: bool,
    rect_sink: Rc<Cell<Rect>>,
) {
    let (colors, hovered, has_checks) = (rows.colors, rows.hovered, rows.has_checks);
    let color = if !item.enabled {
        colors.tertiary_label
    } else if item.destructive {
        destructive_label(&colors)
    } else {
        colors.label.with_alpha(0.96)
    };
    let is_hovered = rows.gesture_hover.or_else(|| hovered.get()) == Some(index);
    let highlight = if colors.is_dark {
        Color::from_rgba_u8(120, 120, 128, 44)
    } else {
        Color::from_rgba_u8(120, 120, 128, 30)
    };
    let checked = item.checked;
    let row = Modifier::empty()
        .fill_max_width()
        .height_in(42.0, f32::INFINITY)
        .report_window_rect(rect_sink)
        .semantics_spec(menu_row_semantics(item, has_checks));
    let row = if item.enabled { row.focusable() } else { row };
    let row = row
        .pointer_input((index, item.enabled), {
            let (gesture, enabled) = (rows.gesture.clone(), item.enabled);
            move |scope: PointerInputScope| {
                follow_row_pointer(scope, enabled.then_some(index), gesture.clone(), hovered)
            }
        })
        .draw_behind(move |scope| {
            if expanded_header {
                let chip = if colors.is_dark {
                    Color::from_rgb_u8(255, 224, 248).with_alpha(0.52)
                } else {
                    Color::BLACK.with_alpha(0.08)
                };
                let size = scope.size();
                scope.draw_round_rect_at(
                    Rect {
                        x: CHIP_INSET_X,
                        y: 0.0,
                        width: (size.width - CHIP_INSET_X * 2.0).max(0.0),
                        height: size.height,
                    },
                    Brush::solid(chip),
                    CornerRadii::uniform(16.0),
                );
            }
            if is_hovered {
                scope.draw_round_rect(Brush::solid(highlight), CornerRadii::uniform(14.0));
            }
        })
        .padding_symmetric(ROW_PADDING_X, ROW_PADDING_Y);

    let label = item.label.clone();
    let subtitle = item.subtitle.clone();
    let icon = item.icon;
    let accordion_chevron = item.keeps_open && subtitle.is_some();
    let secondary = colors.secondary_label;
    let typography = rows.typography.clone();
    Row(
        row,
        RowSpec::default().vertical_alignment(VerticalAlignment::CenterVertically),
        move || {
            let label = label.clone();
            let subtitle = subtitle.clone();
            if has_checks {
                Box(
                    Modifier::empty().width(CHECK_COLUMN),
                    BoxSpec::default(),
                    move || {
                        if checked {
                            crate::icons::Icon(crate::icons::CHECK, None, 16.0, color);
                        }
                    },
                );
            }
            if let Some(icon) = icon {
                crate::icons::Icon(icon, None, ICON_SIZE, color);
                Box(Modifier::empty().width(ICON_GAP), BoxSpec::default(), || {});
            }
            let style = TextStyle {
                span_style: SpanStyle {
                    color: Some(color),
                    font_weight: Some(FontWeight::NORMAL),
                    ..typography.body.span_style.clone()
                },
                ..typography.body.clone()
            };
            if let Some(subtitle) = subtitle {
                let subtitle_style = TextStyle {
                    span_style: SpanStyle {
                        color: Some(secondary),
                        font_size: TextUnit::Sp(13.0),
                        ..typography.footnote.span_style.clone()
                    },
                    ..typography.footnote.clone()
                };
                Column(
                    Modifier::empty().weight(1.0),
                    ColumnSpec::default(),
                    move || {
                        Text(label.clone(), Modifier::empty(), style.clone());
                        Text(subtitle.clone(), Modifier::empty(), subtitle_style.clone());
                    },
                );
            } else {
                Text(label, Modifier::empty().weight(1.0), style);
            }
            if accordion_chevron {
                crate::icons::Icon(crate::icons::CHEVRON_DOWN, None, 18.0, secondary);
            }
        },
    );
}
