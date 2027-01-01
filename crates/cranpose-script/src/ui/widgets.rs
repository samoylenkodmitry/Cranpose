use cranpose_core::key;
use cranpose_text::{FontWeight, SpanStyle, TextStyle, TextUnit};
use cranpose_ui::{
    Alignment, BasicTextField, Box, BoxSpec, Button, ButtonSpec, Column, ColumnSpec,
    HorizontalAlignment, LinearArrangement, Modifier, Row, RowSpec, ScrollState, Spacer, Text,
    VerticalAlignment,
};
use cranpose_ui_graphics::{Brush, Color, CornerRadii, Point, RoundedCornerShape, Stroke};

use super::{
    draw::rect_xywh,
    runtime::ComposeHost,
    store::{TAG_MASK, TAG_SCROLL, TAG_TEXT_STATE, tag_id, tag_index},
};
use crate::{
    error::ScriptError,
    value::{ScriptClosure, ScriptValue},
};

pub(crate) const BUILTIN_CONTROLS: &[&str] = &[
    "Modifier",
    "TextStyle",
    "Column",
    "Row",
    "Box",
    "Card",
    "Surface",
    "Spacer",
    "Divider",
    "Text",
    "Button",
    "TextField",
    "ProgressBar",
    "Slider",
    "Switch",
    "Checkbox",
    "Canvas",
    "LazyColumn",
];

pub(crate) fn default_text_style(color: Color, size_sp: f32) -> TextStyle {
    TextStyle {
        span_style: SpanStyle {
            color: Some(color),
            font_size: TextUnit::Sp(size_sp),
            ..SpanStyle::default()
        },
        ..TextStyle::default()
    }
}

pub(crate) fn build_text_style(
    host: &ComposeHost,
    args: &[ScriptValue],
) -> Result<ScriptValue, ScriptError> {
    let size = args
        .first()
        .and_then(|v| v.as_f32().ok())
        .unwrap_or(14.0)
        .clamp(6.0, 96.0);
    let color = args
        .get(1)
        .and_then(|v| host.arena.borrow().color(v))
        .unwrap_or_else(|| Color::from_rgb_u8(241, 245, 249));
    let weight = args.get(2).and_then(|v| match v {
        ScriptValue::Str(s) => match s.trim().to_ascii_lowercase().as_str() {
            "bold" => Some(FontWeight::BOLD),
            "semibold" | "semi_bold" => Some(FontWeight::SEMI_BOLD),
            "medium" => Some(FontWeight::MEDIUM),
            "light" => Some(FontWeight::LIGHT),
            _ => Some(FontWeight::NORMAL),
        },
        ScriptValue::Int(w) => Some(FontWeight::new(
            u16::try_from((*w).clamp(1, 1000)).unwrap_or(400),
        )),
        _ => None,
    });
    let style = TextStyle {
        span_style: SpanStyle {
            color: Some(color),
            font_size: TextUnit::Sp(size),
            font_weight: weight,
            ..SpanStyle::default()
        },
        ..TextStyle::default()
    };
    Ok(host.arena.borrow_mut().push_style(style))
}

pub(crate) fn compose_builtin_widget(
    host: &ComposeHost,
    name: &str,
    args: &[ScriptValue],
) -> Option<Result<ScriptValue, ScriptError>> {
    let res = match name {
        "Column" => compose_column(host, args),
        "Row" => compose_row(host, args),
        "Box" => compose_box(host, args),
        "Card" | "Surface" => compose_card(host, name, args),
        "Spacer" => compose_spacer(host, args),
        "Divider" => compose_divider(host, args),
        "Text" => compose_text(host, args),
        "Button" => compose_button(host, args),
        "TextField" => compose_text_field(host, args),
        "ProgressBar" => compose_progress_bar(host, args),
        "Slider" => compose_slider(host, args),
        "Switch" => compose_switch(host, args),
        "Checkbox" => compose_checkbox(host, args),
        "Canvas" => compose_canvas(host, args),
        "LazyColumn" => compose_lazy_column(host, args),
        _ => return None,
    };
    Some(res)
}

fn parse_container_args(
    host: &ComposeHost,
    args: &[ScriptValue],
) -> (
    Modifier,
    LinearArrangement,
    Alignment,
    Option<ScriptClosure>,
) {
    let arena = host.arena.borrow();
    let mut modifier = Modifier::empty();
    let mut arr = LinearArrangement::Start;
    let mut align = Alignment::TOP_START;
    let mut content = None;
    for value in args {
        if let Some(m) = arena.modifier(value) {
            modifier = m;
        } else if let Some(a) = arena.arrangement(value) {
            arr = a;
        } else if let Some(al) = arena.alignment(value) {
            align = al;
        } else if let Some(cl) = value.as_closure() {
            content = Some(cl);
        }
    }
    (modifier, arr, align, content)
}

fn compose_column(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Column")?;
    let (modifier, arr, align, content) = parse_container_args(host, args);
    let spec = ColumnSpec {
        vertical_arrangement: arr,
        horizontal_alignment: align.horizontal,
    };
    let node_key = host.arena.borrow_mut().next_node_key();
    let child = host.child_host();
    key(node_key, move || {
        Column(modifier.clone(), spec, move || {
            if let Some(ref cl) = content {
                child.invoke_content_closure(cl);
            }
        });
    });
    Ok(ScriptValue::Null)
}

fn compose_row(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Row")?;
    let (modifier, arr, align, content) = parse_container_args(host, args);
    let spec = RowSpec {
        horizontal_arrangement: arr,
        vertical_alignment: align.vertical,
    };
    let node_key = host.arena.borrow_mut().next_node_key();
    let child = host.child_host();
    key(node_key, move || {
        Row(modifier.clone(), spec, move || {
            if let Some(ref cl) = content {
                child.invoke_content_closure(cl);
            }
        });
    });
    Ok(ScriptValue::Null)
}

fn compose_box(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Box")?;
    let (modifier, _, align, content) = parse_container_args(host, args);
    let spec = BoxSpec {
        content_alignment: align,
        propagate_min_constraints: false,
    };
    let node_key = host.arena.borrow_mut().next_node_key();
    let child = host.child_host();
    key(node_key, move || {
        Box(modifier.clone(), spec, move || {
            if let Some(ref cl) = content {
                child.invoke_content_closure(cl);
            }
        });
    });
    Ok(ScriptValue::Null)
}

fn compose_card(
    host: &ComposeHost,
    name: &str,
    args: &[ScriptValue],
) -> Result<ScriptValue, ScriptError> {
    host.require_compose(name)?;
    let (mut modifier, bg, border, radius, content) = {
        let arena = host.arena.borrow();
        let mut m = Modifier::empty();
        let mut colors = Vec::new();
        let mut rad = 12.0_f32;
        let mut cl = None;
        for value in args {
            if let Some(mv) = arena.modifier(value) {
                m = mv;
            } else if let Some(c) = arena.color(value) {
                colors.push(c);
            } else if let Some(c) = value.as_closure() {
                cl = Some(c);
            } else if let Ok(r) = value.as_f32() {
                rad = r;
            }
        }
        let bg = colors
            .first()
            .copied()
            .unwrap_or_else(|| Color::from_rgb_u8(20, 29, 46));
        let bd = colors
            .get(1)
            .copied()
            .unwrap_or_else(|| Color::from_rgb_u8(46, 64, 96));
        (m, bg, bd, rad, cl)
    };
    modifier = modifier
        .background(bg)
        .rounded_corners(radius)
        .border(1.0, border, RoundedCornerShape::uniform(radius))
        .padding(12.0);
    let node_key = host.arena.borrow_mut().next_node_key();
    let child = host.child_host();
    key(node_key, move || {
        Box(modifier.clone(), BoxSpec::default(), move || {
            if let Some(ref cl) = content {
                child.invoke_content_closure(cl);
            }
        });
    });
    Ok(ScriptValue::Null)
}

fn compose_spacer(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Spacer")?;
    let modifier = match args.first() {
        Some(value) => host.arena.borrow().modifier(value).unwrap_or_else(|| {
            let dp = value.as_f32().unwrap_or(8.0);
            Modifier::empty().size_points(dp, dp)
        }),
        None => Modifier::empty().size_points(8.0, 8.0),
    };
    let node_key = host.arena.borrow_mut().next_node_key();
    key(node_key, move || {
        Spacer(modifier);
    });
    Ok(ScriptValue::Null)
}

fn compose_divider(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Divider")?;
    let (mut modifier, color, thick) = {
        let arena = host.arena.borrow();
        let mut m = Modifier::empty().fill_max_width();
        let mut col = Color::from_rgb_u8(46, 64, 96);
        let mut t = 1.0_f32;
        for value in args {
            if let Some(mv) = arena.modifier(value) {
                m = mv;
            } else if let Some(c) = arena.color(value) {
                col = c;
            } else if let Ok(tv) = value.as_f32() {
                t = tv;
            }
        }
        (m, col, t)
    };
    modifier = modifier.height(thick).background(color);
    let node_key = host.arena.borrow_mut().next_node_key();
    key(node_key, move || {
        Spacer(modifier);
    });
    Ok(ScriptValue::Null)
}

fn compose_text(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Text")?;
    let text = args.first().map_or_default(ScriptValue::to_display);
    let (modifier, style) = {
        let arena = host.arena.borrow();
        let mut m = Modifier::empty();
        let mut style_override = None;
        let mut col = Color::from_rgb_u8(241, 245, 249);
        let mut size = 14.0_f32;
        for value in args.iter().skip(1) {
            if let Some(mv) = arena.modifier(value) {
                m = mv;
            } else if let Some(sv) = arena.style(value) {
                style_override = Some(sv);
            } else if let Some(cv) = arena.color(value) {
                col = cv;
            } else if let Ok(fv) = value.as_f32() {
                size = fv;
            }
        }
        (
            m,
            style_override.unwrap_or_else(|| default_text_style(col, size)),
        )
    };
    let node_key = host.arena.borrow_mut().next_node_key();
    key(node_key, move || {
        Text(text, modifier, style);
    });
    Ok(ScriptValue::Null)
}

fn compose_button(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Button")?;
    let mut closures = Vec::new();
    let mut label = None;
    let mut custom_mod = None;
    let mut bg = Color::from_rgb_u8(37, 99, 235);
    let mut radius = 8.0_f32;
    {
        let arena = host.arena.borrow();
        for value in args {
            if let Some(cl) = value.as_closure() {
                closures.push(cl);
            } else if let Some(m) = arena.modifier(value) {
                custom_mod = Some(m);
            } else if let Some(c) = arena.color(value) {
                bg = c;
            } else if let Some(s) = value.as_str() {
                label = Some(s.to_string());
            } else if let Ok(r) = value.as_f32() {
                radius = r;
            }
        }
    }
    let on_click = closures
        .first()
        .cloned()
        .map(|c| host.make_event_callback(c));
    let content_cl = closures.get(1).cloned();
    let modifier = custom_mod.unwrap_or_else(|| {
        Modifier::empty()
            .background(bg)
            .rounded_corners(radius)
            .padding_symmetric(14.0, 8.0)
    });
    let node_key = host.arena.borrow_mut().next_node_key();
    let child = host.child_host();
    key(node_key, move || {
        let cb = on_click.clone();
        let body = content_cl.clone();
        let lbl = label.clone();
        let h = child.child_host();
        Button(
            modifier.clone(),
            ButtonSpec::default(),
            move || {
                if let Some(ref handler) = cb {
                    handler(Vec::new());
                }
            },
            move || {
                if let Some(ref cl) = body {
                    h.invoke_content_closure(cl);
                } else if let Some(ref s) = lbl {
                    Text(
                        s.clone(),
                        Modifier::empty(),
                        default_text_style(Color::from_rgb_u8(248, 250, 252), 13.0),
                    );
                }
            },
        );
    });
    Ok(ScriptValue::Null)
}

fn compose_text_field(
    host: &ComposeHost,
    args: &[ScriptValue],
) -> Result<ScriptValue, ScriptError> {
    host.require_compose("TextField")?;
    let raw = args
        .first()
        .and_then(ScriptValue::as_opaque)
        .filter(|id| (id & TAG_MASK) == TAG_TEXT_STATE)
        .ok_or_else(|| {
            ScriptError::Runtime("TextField expects remember_text_state(...)".to_string())
        })?;
    let state = host
        .store
        .borrow()
        .text_states
        .get(tag_index(raw))
        .copied()
        .ok_or_else(|| ScriptError::Runtime("invalid TextFieldState handle".to_string()))?;
    let modifier = args
        .get(1)
        .and_then(|v| host.arena.borrow().modifier(v))
        .unwrap_or_else(|| {
            Modifier::empty()
                .fill_max_width()
                .background(Color::from_rgb_u8(15, 23, 42))
                .rounded_corners(8.0)
                .border(
                    1.0,
                    Color::from_rgb_u8(56, 78, 114),
                    RoundedCornerShape::uniform(8.0),
                )
                .padding_symmetric(10.0, 8.0)
        });
    let style = args
        .get(2)
        .and_then(|v| host.arena.borrow().style(v))
        .unwrap_or_else(|| default_text_style(Color::from_rgb_u8(241, 245, 249), 13.0));
    let node_key = host.arena.borrow_mut().next_node_key();
    key(node_key, move || {
        BasicTextField(state, modifier, style);
    });
    Ok(ScriptValue::Null)
}

fn compose_progress_bar(
    host: &ComposeHost,
    args: &[ScriptValue],
) -> Result<ScriptValue, ScriptError> {
    host.require_compose("ProgressBar")?;
    let progress = args
        .first()
        .and_then(|v| v.as_f32().ok())
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let (modifier, accent, track, height) = {
        let arena = host.arena.borrow();
        let mut m = Modifier::empty().fill_max_width();
        let mut cols = Vec::new();
        let mut h = 10.0_f32;
        for value in args.iter().skip(1) {
            if let Some(mv) = arena.modifier(value) {
                m = mv;
            } else if let Some(c) = arena.color(value) {
                cols.push(c);
            } else if let Ok(fv) = value.as_f32() {
                h = fv.clamp(2.0, 48.0);
            }
        }
        (
            m,
            cols.first()
                .copied()
                .unwrap_or_else(|| Color::from_rgb_u8(56, 189, 248)),
            cols.get(1)
                .copied()
                .unwrap_or_else(|| Color::from_rgb_u8(30, 41, 59)),
            h,
        )
    };
    let rad = height * 0.5;
    let node_key = host.arena.borrow_mut().next_node_key();
    key(node_key, move || {
        Box(
            modifier.clone().height(height).draw_behind(move |scope| {
                let sz = scope.size();
                scope.draw_round_rect_at(
                    rect_xywh(0.0, 0.0, sz.width, sz.height),
                    Brush::solid(track),
                    CornerRadii::uniform(rad),
                );
                let fill_w = (sz.width * progress).max(if progress > 0.0 { rad } else { 0.0 });
                if fill_w > 0.0 {
                    scope.draw_round_rect_at(
                        rect_xywh(0.0, 0.0, fill_w, sz.height),
                        Brush::horizontal_gradient(
                            vec![accent.with_alpha(0.8), accent],
                            0.0,
                            fill_w,
                        ),
                        CornerRadii::uniform(rad),
                    );
                }
            }),
            BoxSpec::default(),
            || {},
        );
    });
    Ok(ScriptValue::Null)
}

fn compose_slider(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Slider")?;
    let val = args.first().and_then(|v| v.as_f32().ok()).unwrap_or(0.5);
    let on_change = args
        .iter()
        .find_map(ScriptValue::as_closure)
        .map(|c| host.make_event_callback(c));
    let (custom_mod, accent, nums) = {
        let arena = host.arena.borrow();
        let mut custom = None;
        let mut col = Color::from_rgb_u8(56, 189, 248);
        let mut numbers = Vec::new();
        for value in args.iter().skip(1) {
            if let Some(m) = arena.modifier(value) {
                custom = Some(m);
            } else if let Some(c) = arena.color(value) {
                col = c;
            } else if let Ok(n) = value.as_f32() {
                numbers.push(n);
            }
        }
        (custom, col, numbers)
    };
    let min_v = nums.first().copied().unwrap_or(0.0);
    let max_v = nums.get(1).copied().unwrap_or(1.0);
    let width = nums.get(2).copied().unwrap_or(240.0).max(40.0);
    let span = (max_v - min_v).abs().max(1e-5);
    let frac = ((val - min_v) / span).clamp(0.0, 1.0);
    let base_mod = custom_mod.unwrap_or_else(|| Modifier::empty().width(width));
    let node_key = host.arena.borrow_mut().next_node_key();
    key(node_key, move || {
        let cb = on_change.clone();
        Box(
            base_mod
                .clone()
                .height(24.0)
                .clickable(move |pt| {
                    let t = (pt.x / width).clamp(0.0, 1.0);
                    let next_val = min_v + t * (max_v - min_v);
                    if let Some(ref handler) = cb {
                        handler(vec![ScriptValue::Float(f64::from(next_val))]);
                    }
                })
                .draw_behind(move |scope| {
                    let sz = scope.size();
                    let cy = sz.height * 0.5;
                    scope.draw_round_rect_at(
                        rect_xywh(0.0, cy - 3.0, sz.width, 6.0),
                        Brush::solid(Color::from_rgb_u8(38, 52, 78)),
                        CornerRadii::uniform(3.0),
                    );
                    let tx = (sz.width * frac).clamp(8.0, (sz.width - 8.0).max(8.0));
                    scope.draw_round_rect_at(
                        rect_xywh(0.0, cy - 3.0, tx, 6.0),
                        Brush::horizontal_gradient(vec![accent.with_alpha(0.75), accent], 0.0, tx),
                        CornerRadii::uniform(3.0),
                    );
                    scope.draw_circle(
                        Brush::solid(Color::from_rgb_u8(248, 250, 252)),
                        Point::new(tx, cy),
                        8.5,
                    );
                    scope.draw_circle_stroked(
                        Brush::solid(accent),
                        Point::new(tx, cy),
                        8.5,
                        Stroke::new(2.0),
                    );
                }),
            BoxSpec::default(),
            || {},
        );
    });
    Ok(ScriptValue::Null)
}

fn parse_toggle_style(
    host: &ComposeHost,
    args: &[ScriptValue],
    default_accent: Color,
) -> (bool, Color, Modifier) {
    let checked = args.first().is_some_and(ScriptValue::is_truthy);
    let arena = host.arena.borrow();
    let accent = args
        .iter()
        .find_map(|v| arena.color(v))
        .unwrap_or(default_accent);
    let extra = args
        .iter()
        .find_map(|v| arena.modifier(v))
        .unwrap_or_else(Modifier::empty);
    (checked, accent, extra)
}

fn compose_switch(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Switch")?;
    let (checked, accent, extra_mod) =
        parse_toggle_style(host, args, Color::from_rgb_u8(52, 211, 153));
    let on_change = args
        .iter()
        .find_map(ScriptValue::as_closure)
        .map(|c| host.make_event_callback(c));
    let node_key = host.arena.borrow_mut().next_node_key();
    key(node_key, move || {
        let cb = on_change.clone();
        let bg = if checked {
            accent
        } else {
            Color::from_rgb_u8(51, 65, 85)
        };
        let knob_x = if checked { 32.0 } else { 12.0 };
        Box(
            extra_mod
                .clone()
                .size_points(44.0, 24.0)
                .clickable(move |_| {
                    if let Some(ref handler) = cb {
                        handler(vec![ScriptValue::Bool(!checked)]);
                    }
                })
                .draw_behind(move |scope| {
                    scope.draw_round_rect_at(
                        rect_xywh(0.0, 0.0, 44.0, 24.0),
                        Brush::solid(bg),
                        CornerRadii::uniform(12.0),
                    );
                    scope.draw_circle(
                        Brush::solid(Color::from_rgb_u8(248, 250, 252)),
                        Point::new(knob_x, 12.0),
                        9.0,
                    );
                }),
            BoxSpec::default(),
            || {},
        );
    });
    Ok(ScriptValue::Null)
}

fn compose_checkbox(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Checkbox")?;
    let (checked, accent, extra_mod) =
        parse_toggle_style(host, args, Color::from_rgb_u8(56, 189, 248));
    let on_change = args
        .iter()
        .find_map(ScriptValue::as_closure)
        .map(|c| host.make_event_callback(c));
    let label = args
        .iter()
        .find_map(ScriptValue::as_str)
        .map(str::to_string);
    let node_key = host.arena.borrow_mut().next_node_key();
    key(node_key, move || {
        let cb = on_change.clone();
        let lbl = label.clone();
        Row(
            extra_mod.clone().clickable(move |_| {
                if let Some(ref handler) = cb {
                    handler(vec![ScriptValue::Bool(!checked)]);
                }
            }),
            RowSpec {
                horizontal_arrangement: LinearArrangement::SpacedBy(8.0),
                vertical_alignment: VerticalAlignment::CenterVertically,
            },
            move || {
                Box(
                    Modifier::empty()
                        .size_points(20.0, 20.0)
                        .draw_behind(move |scope| {
                            let r = rect_xywh(0.0, 0.0, 20.0, 20.0);
                            if checked {
                                scope.draw_round_rect_at(
                                    r,
                                    Brush::solid(accent),
                                    CornerRadii::uniform(5.0),
                                );
                                let mark = Brush::solid(Color::from_rgb_u8(15, 23, 42));
                                scope.draw_line(
                                    mark.clone(),
                                    Point::new(4.5, 10.5),
                                    Point::new(8.5, 14.5),
                                    Stroke::new(2.2),
                                );
                                scope.draw_line(
                                    mark,
                                    Point::new(8.5, 14.5),
                                    Point::new(15.5, 5.5),
                                    Stroke::new(2.2),
                                );
                            } else {
                                scope.draw_round_rect_at(
                                    r,
                                    Brush::solid(Color::from_rgb_u8(15, 23, 42)),
                                    CornerRadii::uniform(5.0),
                                );
                                scope.draw_round_rect_at_stroked(
                                    r,
                                    Brush::solid(Color::from_rgb_u8(100, 116, 139)),
                                    CornerRadii::uniform(5.0),
                                    Stroke::new(1.5),
                                );
                            }
                        }),
                    BoxSpec::default(),
                    || {},
                );
                if let Some(ref text) = lbl {
                    Text(
                        text.clone(),
                        Modifier::empty(),
                        default_text_style(Color::from_rgb_u8(226, 232, 240), 13.0),
                    );
                }
            },
        );
    });
    Ok(ScriptValue::Null)
}

fn compose_canvas(host: &ComposeHost, args: &[ScriptValue]) -> Result<ScriptValue, ScriptError> {
    host.require_compose("Canvas")?;
    let modifier = args
        .first()
        .and_then(|v| host.arena.borrow().modifier(v))
        .unwrap_or_else(|| Modifier::empty().fill_max_width().height(120.0));
    let cl = args
        .iter()
        .find_map(ScriptValue::as_closure)
        .ok_or_else(|| ScriptError::Runtime("Canvas(modifier, |c| { ... })".to_string()))?;
    let draw_cb = host.make_draw_callback(cl);
    let node_key = host.arena.borrow_mut().next_node_key();
    key(node_key, move || {
        Box(
            modifier.draw_behind(move |scope| draw_cb(scope)),
            BoxSpec::default(),
            || {},
        );
    });
    Ok(ScriptValue::Null)
}

fn compose_lazy_column(
    host: &ComposeHost,
    args: &[ScriptValue],
) -> Result<ScriptValue, ScriptError> {
    host.require_compose("LazyColumn")?;
    let count = usize::try_from(
        args.first()
            .and_then(|v| v.as_i64().ok())
            .unwrap_or(0)
            .clamp(0, 500),
    )
    .unwrap_or(0);
    let modifier = args
        .iter()
        .find_map(|v| host.arena.borrow().modifier(v))
        .unwrap_or_else(|| Modifier::empty().fill_max_width());
    let spacing = args
        .iter()
        .skip(1)
        .find_map(|v| v.as_f32().ok())
        .unwrap_or(6.0);
    let cl = args
        .iter()
        .find_map(ScriptValue::as_closure)
        .ok_or_else(|| {
            ScriptError::Runtime("LazyColumn(count, modifier?, spacing?, |i| { ... })".to_string())
        })?;
    let scroll_key = host.arena.borrow_mut().next_auto_key("lazy_scr");
    let scroll = {
        let mut st = host.store.borrow_mut();
        if let Some(h) = st.find_remember(&scroll_key).and_then(|v| v.as_opaque()) {
            st.scrolls[tag_index(h)]
        } else {
            let s = ScrollState::new(0.0);
            let idx = st.scrolls.len();
            st.scrolls.push(s);
            st.put_remember(scroll_key, tag_id(TAG_SCROLL, idx));
            s
        }
    };
    let node_key = host.arena.borrow_mut().next_node_key();
    let child = host.child_host();
    key(node_key, move || {
        let cl_outer = cl.clone();
        let h = child.child_host();
        Column(
            modifier.vertical_scroll(scroll, false),
            ColumnSpec {
                vertical_arrangement: LinearArrangement::SpacedBy(spacing),
                horizontal_alignment: HorizontalAlignment::Start,
            },
            move || {
                for index in 0..count {
                    let cl_i = cl_outer.clone();
                    let hi = h.child_host();
                    key(u64::try_from(index).unwrap_or(u64::MAX), move || {
                        hi.invoke_indexed_closure(&cl_i, index);
                    });
                }
            },
        );
    });
    Ok(ScriptValue::Null)
}
