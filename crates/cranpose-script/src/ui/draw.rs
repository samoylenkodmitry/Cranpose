use cranpose_ui_graphics::{Brush, CornerRadii, DrawScope, Point, Rect, Size, Stroke};

use super::store::FrameArena;
use crate::{error::ScriptError, value::ScriptValue};

#[derive(Clone)]
pub(crate) enum ScriptDrawOp {
    Content,
    Rect(Rect, Brush),
    RoundRect(Rect, f32, Brush),
    StrokeRect(Rect, f32, Brush),
    StrokeRoundRect(Rect, f32, f32, Brush),
    Circle(Point, f32, Brush),
    StrokeCircle(Point, f32, f32, Brush),
    Line(Point, Point, f32, Brush),
}

pub(crate) fn rect_xywh(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_origin_size(Point::new(x, y), Size::new(w, h))
}

pub(crate) fn replay_draw_ops(ops: &[ScriptDrawOp], scope: &mut dyn DrawScope) {
    for op in ops {
        match op {
            ScriptDrawOp::Content => scope.draw_content(),
            ScriptDrawOp::Rect(r, b) => scope.draw_rect_at(*r, b.clone()),
            ScriptDrawOp::RoundRect(r, rad, b) => {
                scope.draw_round_rect_at(*r, b.clone(), CornerRadii::uniform(*rad));
            }
            ScriptDrawOp::StrokeRect(r, w, b) => {
                scope.draw_rect_at_stroked(*r, b.clone(), Stroke::new(*w));
            }
            ScriptDrawOp::StrokeRoundRect(r, rad, w, b) => {
                scope.draw_round_rect_at_stroked(
                    *r,
                    b.clone(),
                    CornerRadii::uniform(*rad),
                    Stroke::new(*w),
                );
            }
            ScriptDrawOp::Circle(c, rad, b) => scope.draw_circle(b.clone(), *c, *rad),
            ScriptDrawOp::StrokeCircle(c, rad, w, b) => {
                scope.draw_circle_stroked(b.clone(), *c, *rad, Stroke::new(*w));
            }
            ScriptDrawOp::Line(a, b, w, br) => {
                scope.draw_line(br.clone(), *a, *b, Stroke::new(*w));
            }
        }
    }
}

fn req_f(args: &[ScriptValue], index: usize, name: &str) -> Result<f32, ScriptError> {
    args.get(index)
        .ok_or_else(|| ScriptError::Runtime(format!("Canvas.{name}: missing arg {index}")))?
        .as_f32()
}

fn req_brush(
    arena: &FrameArena,
    args: &[ScriptValue],
    index: usize,
    name: &str,
) -> Result<Brush, ScriptError> {
    let val = args
        .get(index)
        .ok_or_else(|| ScriptError::Runtime(format!("Canvas.{name}: missing paint arg")))?;
    arena
        .brush(val)
        .ok_or_else(|| ScriptError::Runtime(format!("Canvas.{name}: expected Color or Brush")))
}

fn req_rect(args: &[ScriptValue], name: &str) -> Result<Rect, ScriptError> {
    Ok(rect_xywh(
        req_f(args, 0, name)?,
        req_f(args, 1, name)?,
        req_f(args, 2, name)?,
        req_f(args, 3, name)?,
    ))
}

pub(crate) fn eval_draw_method(
    arena: &mut FrameArena,
    name: &str,
    args: &[ScriptValue],
) -> Result<ScriptValue, ScriptError> {
    match name {
        "width" => return Ok(ScriptValue::Float(f64::from(arena.draw_size.width))),
        "height" => return Ok(ScriptValue::Float(f64::from(arena.draw_size.height))),
        "draw_content" => arena.draw_ops.push(ScriptDrawOp::Content),
        _ => {
            let op = build_draw_op(arena, name, args)?;
            arena.draw_ops.push(op);
        }
    }
    Ok(ScriptValue::Null)
}

fn build_draw_op(
    arena: &FrameArena,
    name: &str,
    args: &[ScriptValue],
) -> Result<ScriptDrawOp, ScriptError> {
    match name {
        "rect" | "round_rect" | "stroke_rect" | "stroke_round_rect" => {
            build_rect_op(arena, name, args)
        }
        "circle" => build_circle_op(arena, name, args, false),
        "stroke_circle" => build_circle_op(arena, name, args, true),
        "line" => build_line_op(arena, name, args),
        _ => Err(ScriptError::Runtime(format!("unknown Canvas.{name}()"))),
    }
}

fn build_rect_op(
    arena: &FrameArena,
    name: &str,
    args: &[ScriptValue],
) -> Result<ScriptDrawOp, ScriptError> {
    let rect = req_rect(args, name)?;
    match name {
        "rect" => Ok(ScriptDrawOp::Rect(rect, req_brush(arena, args, 4, name)?)),
        "round_rect" => Ok(ScriptDrawOp::RoundRect(
            rect,
            req_f(args, 4, name)?,
            req_brush(arena, args, 5, name)?,
        )),
        "stroke_rect" => Ok(ScriptDrawOp::StrokeRect(
            rect,
            req_f(args, 4, name)?,
            req_brush(arena, args, 5, name)?,
        )),
        _ => Ok(ScriptDrawOp::StrokeRoundRect(
            rect,
            req_f(args, 4, name)?,
            req_f(args, 5, name)?,
            req_brush(arena, args, 6, name)?,
        )),
    }
}

fn build_circle_op(
    arena: &FrameArena,
    name: &str,
    args: &[ScriptValue],
    stroked: bool,
) -> Result<ScriptDrawOp, ScriptError> {
    let center = Point::new(req_f(args, 0, name)?, req_f(args, 1, name)?);
    let radius = req_f(args, 2, name)?;
    if stroked {
        Ok(ScriptDrawOp::StrokeCircle(
            center,
            radius,
            req_f(args, 3, name)?,
            req_brush(arena, args, 4, name)?,
        ))
    } else {
        Ok(ScriptDrawOp::Circle(
            center,
            radius,
            req_brush(arena, args, 3, name)?,
        ))
    }
}

fn build_line_op(
    arena: &FrameArena,
    name: &str,
    args: &[ScriptValue],
) -> Result<ScriptDrawOp, ScriptError> {
    Ok(ScriptDrawOp::Line(
        Point::new(req_f(args, 0, name)?, req_f(args, 1, name)?),
        Point::new(req_f(args, 2, name)?, req_f(args, 3, name)?),
        req_f(args, 4, name)?,
        req_brush(arena, args, 5, name)?,
    ))
}
