use cranpose_ui_graphics::{Brush, Color, Point};

use super::store::FrameArena;
use crate::{error::ScriptError, value::ScriptValue};

pub(crate) fn color_rgba(r: u8, g: u8, b: u8, a: f32) -> Color {
    Color::from_rgb_u8(r, g, b).with_alpha(a.clamp(0.0, 1.0))
}

pub(crate) fn named_color(name: &str) -> Result<Color, ScriptError> {
    match name {
        "white" => Ok(Color::WHITE),
        "black" => Ok(Color::BLACK),
        "transparent" => Ok(Color::TRANSPARENT),
        "red" => Ok(Color::from_rgb_u8(239, 68, 68)),
        "green" => Ok(Color::from_rgb_u8(34, 197, 94)),
        "blue" => Ok(Color::from_rgb_u8(59, 130, 246)),
        "cyan" => Ok(Color::from_rgb_u8(56, 189, 248)),
        "amber" => Ok(Color::from_rgb_u8(245, 158, 11)),
        "violet" => Ok(Color::from_rgb_u8(139, 92, 246)),
        "rose" => Ok(Color::from_rgb_u8(244, 63, 94)),
        "emerald" => Ok(Color::from_rgb_u8(16, 185, 129)),
        "slate" => Ok(Color::from_rgb_u8(100, 116, 139)),
        _ => Err(ScriptError::Runtime(format!("unknown Color.{name}"))),
    }
}

pub(crate) fn parse_hex_color(raw: &str) -> Result<Color, ScriptError> {
    let hex = raw.trim().trim_start_matches('#');
    let byte = |offset: usize| {
        hex.get(offset..offset + 2)
            .ok_or_else(|| ScriptError::Runtime("invalid hex color".to_string()))
            .and_then(|slice| {
                u8::from_str_radix(slice, 16)
                    .map_err(|_| ScriptError::Runtime("invalid hex color".to_string()))
            })
    };
    match hex.len() {
        6 => Ok(color_rgba(byte(0)?, byte(2)?, byte(4)?, 1.0)),
        8 => Ok(color_rgba(
            byte(0)?,
            byte(2)?,
            byte(4)?,
            f32::from(byte(6)?) / 255.0,
        )),
        _ => Err(ScriptError::Runtime(
            "hex color expects #RRGGBB or #RRGGBBAA".to_string(),
        )),
    }
}

pub(crate) fn hsv_to_color(h: f32, s: f32, v: f32, a: f32) -> Color {
    let hue = ((h % 360.0) + 360.0) % 360.0;
    let sat = s.clamp(0.0, 1.0);
    let val = v.clamp(0.0, 1.0);
    let c = val * sat;
    let x = c * (1.0 - (((hue / 60.0) % 2.0) - 1.0).abs());
    let m = val - c;
    let (r, g, b) = if hue < 60.0 {
        (c, x, 0.0)
    } else if hue < 120.0 {
        (x, c, 0.0)
    } else if hue < 180.0 {
        (0.0, c, x)
    } else if hue < 240.0 {
        (0.0, x, c)
    } else if hue < 300.0 {
        (x, 0.0, c)
    } else {
        (c, 0.0, x)
    };
    Color::rgba(r + m, g + m, b + m, a.clamp(0.0, 1.0))
}

fn channel_u8(args: &[ScriptValue], index: usize, sig: &str) -> Result<u8, ScriptError> {
    let raw = args
        .get(index)
        .ok_or_else(|| ScriptError::Runtime(sig.to_string()))?
        .as_i64()?
        .clamp(0, 255);
    Ok(u8::try_from(raw).unwrap_or(255))
}

fn req_f32(args: &[ScriptValue], index: usize, sig: &str) -> Result<f32, ScriptError> {
    args.get(index)
        .ok_or_else(|| ScriptError::Runtime(sig.to_string()))?
        .as_f32()
}

pub(crate) fn eval_color_method(
    arena: &mut FrameArena,
    name: &str,
    args: &[ScriptValue],
) -> Result<ScriptValue, ScriptError> {
    let color = match name {
        "rgb" => color_rgb(args)?,
        "rgba" => color_rgba_args(args)?,
        "hex" => color_hex(args)?,
        "hsv" => color_hsv(args)?,
        "alpha" => color_alpha(arena, args)?,
        "lerp" => color_lerp(arena, args)?,
        _ => return Err(ScriptError::Runtime(format!("unknown Color.{name}()"))),
    };
    Ok(arena.push_color(color))
}

fn color_rgb(args: &[ScriptValue]) -> Result<Color, ScriptError> {
    Ok(color_rgba(
        channel_u8(args, 0, "Color.rgb(r,g,b)")?,
        channel_u8(args, 1, "Color.rgb(r,g,b)")?,
        channel_u8(args, 2, "Color.rgb(r,g,b)")?,
        1.0,
    ))
}

fn color_rgba_args(args: &[ScriptValue]) -> Result<Color, ScriptError> {
    Ok(color_rgba(
        channel_u8(args, 0, "Color.rgba(r,g,b,a)")?,
        channel_u8(args, 1, "Color.rgba(r,g,b,a)")?,
        channel_u8(args, 2, "Color.rgba(r,g,b,a)")?,
        req_f32(args, 3, "Color.rgba(r,g,b,a)")?,
    ))
}

fn color_hex(args: &[ScriptValue]) -> Result<Color, ScriptError> {
    let raw = args
        .first()
        .ok_or_else(|| ScriptError::Runtime("Color.hex(str)".to_string()))?
        .to_display();
    parse_hex_color(&raw)
}

fn color_hsv(args: &[ScriptValue]) -> Result<Color, ScriptError> {
    Ok(hsv_to_color(
        req_f32(args, 0, "Color.hsv(h,s,v)")?,
        req_f32(args, 1, "Color.hsv(h,s,v)")?,
        req_f32(args, 2, "Color.hsv(h,s,v)")?,
        args.get(3).and_then(|v| v.as_f32().ok()).unwrap_or(1.0),
    ))
}

fn color_alpha(arena: &FrameArena, args: &[ScriptValue]) -> Result<Color, ScriptError> {
    let base = args
        .first()
        .and_then(|v| arena.color(v))
        .ok_or_else(|| ScriptError::Runtime("Color.alpha(c,a) expects Color".to_string()))?;
    let alpha = req_f32(args, 1, "Color.alpha(c,a)")?.clamp(0.0, 1.0);
    Ok(base.with_alpha(alpha))
}

fn color_lerp(arena: &FrameArena, args: &[ScriptValue]) -> Result<Color, ScriptError> {
    let c1 = args
        .first()
        .and_then(|v| arena.color(v))
        .ok_or_else(|| ScriptError::Runtime("Color.lerp expects Color".to_string()))?;
    let c2 = args
        .get(1)
        .and_then(|v| arena.color(v))
        .ok_or_else(|| ScriptError::Runtime("Color.lerp expects Color".to_string()))?;
    let t = req_f32(args, 2, "Color.lerp(a,b,t)")?.clamp(0.0, 1.0);
    Ok(Color::rgba(
        c1.r() + (c2.r() - c1.r()) * t,
        c1.g() + (c2.g() - c1.g()) * t,
        c1.b() + (c2.b() - c1.b()) * t,
        c1.a() + (c2.a() - c1.a()) * t,
    ))
}

pub(crate) fn eval_brush_method(
    arena: &mut FrameArena,
    name: &str,
    args: &[ScriptValue],
) -> Result<ScriptValue, ScriptError> {
    let first = args
        .first()
        .ok_or_else(|| ScriptError::Runtime(format!("Brush.{name}: missing argument")))?;
    let brush = match name {
        "solid" => Brush::solid(
            arena
                .color(first)
                .ok_or_else(|| ScriptError::Runtime("Brush.solid expects Color".to_string()))?,
        ),
        "linear" => Brush::linear_gradient(arena.color_list(first)?),
        "linear_range" => brush_linear_range(arena, first, args)?,
        "vertical" => Brush::vertical_gradient_default(arena.color_list(first)?),
        "horizontal" => Brush::horizontal_gradient_default(arena.color_list(first)?),
        "radial" => brush_radial(arena, first, args)?,
        "sweep" => brush_sweep(arena, first, args)?,
        _ => return Err(ScriptError::Runtime(format!("unknown Brush.{name}()"))),
    };
    Ok(arena.push_brush(brush))
}

fn brush_linear_range(
    arena: &FrameArena,
    first: &ScriptValue,
    args: &[ScriptValue],
) -> Result<Brush, ScriptError> {
    let colors = arena.color_list(first)?;
    let sig = "Brush.linear_range(colors,x0,y0,x1,y1)";
    Ok(Brush::linear_gradient_range(
        colors,
        Point::new(req_f32(args, 1, sig)?, req_f32(args, 2, sig)?),
        Point::new(req_f32(args, 3, sig)?, req_f32(args, 4, sig)?),
    ))
}

fn brush_radial(
    arena: &FrameArena,
    first: &ScriptValue,
    args: &[ScriptValue],
) -> Result<Brush, ScriptError> {
    let colors = arena.color_list(first)?;
    let cx = args.get(1).and_then(|v| v.as_f32().ok()).unwrap_or(0.0);
    let cy = args.get(2).and_then(|v| v.as_f32().ok()).unwrap_or(0.0);
    let r = args.get(3).and_then(|v| v.as_f32().ok()).unwrap_or(100.0);
    Ok(Brush::radial_gradient(colors, Point::new(cx, cy), r))
}

fn brush_sweep(
    arena: &FrameArena,
    first: &ScriptValue,
    args: &[ScriptValue],
) -> Result<Brush, ScriptError> {
    let colors = arena.color_list(first)?;
    let cx = args.get(1).and_then(|v| v.as_f32().ok()).unwrap_or(0.0);
    let cy = args.get(2).and_then(|v| v.as_f32().ok()).unwrap_or(0.0);
    Ok(Brush::sweep_gradient(colors, Point::new(cx, cy)))
}
