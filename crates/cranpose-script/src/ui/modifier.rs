use cranpose_ui::Modifier;
use cranpose_ui_graphics::{CornerRadii, GraphicsLayer, RoundedCornerShape, Size};

use super::{
    runtime::ComposeHost,
    store::{TAG_MASK, TAG_SCROLL, tag_index},
};
use crate::{error::ScriptError, value::ScriptValue};

pub(crate) fn apply_modifier(
    host: &ComposeHost,
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<ScriptValue, ScriptError> {
    let next = if let Some(layout_mod) = apply_layout_modifier(base.clone(), name, args)? {
        layout_mod
    } else if let Some(visual_mod) = apply_visual_modifier(host, base.clone(), name, args)? {
        visual_mod
    } else {
        apply_interaction_or_effect_modifier(host, base, name, args)?
    };
    Ok(host.arena.borrow_mut().push_modifier(next))
}

fn req_f(args: &[ScriptValue], index: usize, name: &str) -> Result<f32, ScriptError> {
    args.get(index)
        .ok_or_else(|| ScriptError::Runtime(format!("Modifier.{name}: missing arg {index}")))?
        .as_f32()
}

fn opt_f(args: &[ScriptValue], index: usize, default: f32) -> f32 {
    args.get(index)
        .and_then(|v| v.as_f32().ok())
        .unwrap_or(default)
}

fn apply_layout_modifier(
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Option<Modifier>, ScriptError> {
    if let Some(m) = apply_fill_modifier(base.clone(), name, args)? {
        return Ok(Some(m));
    }
    if let Some(m) = apply_size_modifier(base.clone(), name, args)? {
        return Ok(Some(m));
    }
    apply_padding_modifier(base, name, args)
}

fn apply_fill_modifier(
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Option<Modifier>, ScriptError> {
    let next = match name {
        "fill_max_size" => base.fill_max_size(),
        "fill_max_size_fraction" => base.fill_max_size_fraction(req_f(args, 0, name)?),
        "fill_max_width" => base.fill_max_width(),
        "fill_max_width_fraction" => base.fill_max_width_fraction(req_f(args, 0, name)?),
        "fill_max_height" => base.fill_max_height(),
        "fill_max_height_fraction" => base.fill_max_height_fraction(req_f(args, 0, name)?),
        "weight" => base.weight(req_f(args, 0, name)?),
        "weight_fill" => base.weight_with_fill(
            req_f(args, 0, name)?,
            args.get(1).is_none_or(ScriptValue::is_truthy),
        ),
        _ => return Ok(None),
    };
    Ok(Some(next))
}

fn req_pair(args: &[ScriptValue], name: &str) -> Result<(f32, f32), ScriptError> {
    Ok((req_f(args, 0, name)?, req_f(args, 1, name)?))
}

fn req_quad(args: &[ScriptValue], name: &str) -> Result<(f32, f32, f32, f32), ScriptError> {
    Ok((
        req_f(args, 0, name)?,
        req_f(args, 1, name)?,
        req_f(args, 2, name)?,
        req_f(args, 3, name)?,
    ))
}

fn apply_size_modifier(
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Option<Modifier>, ScriptError> {
    let next = match name {
        "size" => {
            let w = req_f(args, 0, name)?;
            base.size_points(w, opt_f(args, 1, w))
        }
        "size_points" => {
            let (w, h) = req_pair(args, name)?;
            base.size_points(w, h)
        }
        "width" => base.width(req_f(args, 0, name)?),
        "height" => base.height(req_f(args, 0, name)?),
        "required_size" => {
            let w = req_f(args, 0, name)?;
            base.required_size(Size::new(w, opt_f(args, 1, w)))
        }
        "required_width" => base.required_width(req_f(args, 0, name)?),
        "required_height" => base.required_height(req_f(args, 0, name)?),
        "width_in" => {
            let (min_w, max_w) = req_pair(args, name)?;
            base.width_in(min_w, max_w)
        }
        "height_in" => {
            let (min_h, max_h) = req_pair(args, name)?;
            base.height_in(min_h, max_h)
        }
        _ => return Ok(None),
    };
    Ok(Some(next))
}

fn apply_padding_modifier(
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Option<Modifier>, ScriptError> {
    let next = match name {
        "padding" => apply_padding_shorthand(base, args)?,
        "padding_xy" | "padding_symmetric" => {
            let (h, v) = req_pair(args, name)?;
            base.padding_symmetric(h, v)
        }
        "padding_horizontal" => base.padding_horizontal(req_f(args, 0, name)?),
        "padding_vertical" => base.padding_vertical(req_f(args, 0, name)?),
        "padding_each" => {
            let (l, t, r, b) = req_quad(args, name)?;
            base.padding_each(l, t, r, b)
        }
        "offset" => {
            let (x, y) = req_pair(args, name)?;
            base.offset(x, y)
        }
        _ => return Ok(None),
    };
    Ok(Some(next))
}

fn apply_padding_shorthand(base: Modifier, args: &[ScriptValue]) -> Result<Modifier, ScriptError> {
    match args.len() {
        1 => Ok(base.padding(req_f(args, 0, "padding")?)),
        2 => {
            let (h, v) = req_pair(args, "padding")?;
            Ok(base.padding_symmetric(h, v))
        }
        4 => {
            let (l, t, r, b) = req_quad(args, "padding")?;
            Ok(base.padding_each(l, t, r, b))
        }
        _ => Err(ScriptError::Runtime(
            "padding takes 1, 2, or 4 numbers".to_string(),
        )),
    }
}

fn apply_visual_modifier(
    host: &ComposeHost,
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Option<Modifier>, ScriptError> {
    if let Some(m) = apply_paint_modifier(host, base.clone(), name, args)? {
        return Ok(Some(m));
    }
    apply_layer_modifier(base, name, args)
}

fn apply_paint_modifier(
    host: &ComposeHost,
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Option<Modifier>, ScriptError> {
    let next = match name {
        "background" => apply_background(host, base, args)?,
        "background_brush" => apply_background_brush(host, base, args)?,
        "rounded_corners" => base.rounded_corners(req_f(args, 0, name)?),
        "rounded_corner_shape" => base.rounded_corner_shape(RoundedCornerShape::new(
            req_f(args, 0, name)?,
            req_f(args, 1, name)?,
            req_f(args, 2, name)?,
            req_f(args, 3, name)?,
        )),
        "border" => apply_border(host, base, args)?,
        _ => return Ok(None),
    };
    Ok(Some(next))
}

fn apply_background(
    host: &ComposeHost,
    base: Modifier,
    args: &[ScriptValue],
) -> Result<Modifier, ScriptError> {
    let arg = args
        .first()
        .ok_or_else(|| ScriptError::Runtime("Modifier.background(color_or_brush)".to_string()))?;
    let (color, brush) = {
        let arena = host.arena.borrow();
        (arena.color(arg), arena.brush(arg))
    };
    if let Some(c) = color {
        Ok(base.background(c))
    } else if let Some(b) = brush {
        Ok(base.draw_behind(move |scope| scope.draw_rect(b.clone())))
    } else {
        Err(ScriptError::Runtime(
            "background expects Color or Brush".to_string(),
        ))
    }
}

fn apply_background_brush(
    host: &ComposeHost,
    base: Modifier,
    args: &[ScriptValue],
) -> Result<Modifier, ScriptError> {
    let arg = args.first().ok_or_else(|| {
        ScriptError::Runtime("Modifier.background_brush(brush, radius?)".to_string())
    })?;
    let brush = host
        .arena
        .borrow()
        .brush(arg)
        .ok_or_else(|| ScriptError::Runtime("expected Brush or Color".to_string()))?;
    let rad = opt_f(args, 1, 0.0);
    Ok(base.draw_behind(move |scope| {
        if rad > 0.0 {
            scope.draw_round_rect(brush.clone(), CornerRadii::uniform(rad));
        } else {
            scope.draw_rect(brush.clone());
        }
    }))
}

fn apply_border(
    host: &ComposeHost,
    base: Modifier,
    args: &[ScriptValue],
) -> Result<Modifier, ScriptError> {
    let width = req_f(args, 0, "border")?;
    let arg = args.get(1).ok_or_else(|| {
        ScriptError::Runtime("Modifier.border(width, paint, radius?)".to_string())
    })?;
    let brush = host
        .arena
        .borrow()
        .brush(arg)
        .ok_or_else(|| ScriptError::Runtime("border expects Color or Brush".to_string()))?;
    let rad = opt_f(args, 2, 0.0);
    Ok(base.border(width, brush, RoundedCornerShape::uniform(rad)))
}

fn apply_layer_modifier(
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Option<Modifier>, ScriptError> {
    let next = match name {
        "clip_to_bounds" => base.clip_to_bounds(),
        "z_index" => base.z_index(req_f(args, 0, name)?),
        "shadow" => base.shadow(req_f(args, 0, name)?),
        "alpha" => base.graphics_layer_value(GraphicsLayer {
            alpha: req_f(args, 0, name)?.clamp(0.0, 1.0),
            ..GraphicsLayer::DEFAULT
        }),
        "scale" => base.scale(req_f(args, 0, name)?),
        "scale_xy" => base.scale_xy(req_f(args, 0, name)?, req_f(args, 1, name)?),
        "rotate" => base.rotate(req_f(args, 0, name)?),
        "graphics_layer" => base.graphics_layer_value(GraphicsLayer {
            scale_x: opt_f(args, 0, 1.0),
            scale_y: opt_f(args, 1, 1.0),
            rotation_z: opt_f(args, 2, 0.0),
            translation_x: opt_f(args, 3, 0.0),
            translation_y: opt_f(args, 4, 0.0),
            alpha: opt_f(args, 5, 1.0).clamp(0.0, 1.0),
            shadow_elevation: opt_f(args, 6, 0.0),
            ..GraphicsLayer::DEFAULT
        }),
        _ => return Ok(None),
    };
    Ok(Some(next))
}

fn apply_interaction_or_effect_modifier(
    host: &ComposeHost,
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Modifier, ScriptError> {
    match name {
        "clickable" | "clickable_xy" | "clickable_on_press" => {
            apply_clickable_modifier(host, base, name, args)
        }
        "vertical_scroll" | "horizontal_scroll" => apply_scroll_modifier(host, base, name, args),
        "draw_behind" | "draw_with_content" => apply_draw_modifier(host, base, name, args),
        "render_effect" => apply_shader_effect(host, base, args, false),
        "backdrop_effect" => apply_shader_effect(host, base, args, true),
        _ => Err(ScriptError::Runtime(format!("unknown Modifier.{name}()"))),
    }
}

fn apply_clickable_modifier(
    host: &ComposeHost,
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Modifier, ScriptError> {
    let cl = args
        .first()
        .and_then(ScriptValue::as_closure)
        .ok_or_else(|| ScriptError::Runtime(format!("{name} expects closure")))?;
    let cb = host.make_event_callback(cl);
    match name {
        "clickable" => Ok(base.clickable(move |_| cb(Vec::new()))),
        "clickable_xy" => Ok(base.clickable(move |pt| {
            cb(vec![
                ScriptValue::Float(f64::from(pt.x)),
                ScriptValue::Float(f64::from(pt.y)),
            ]);
        })),
        _ => {
            let cb_click = args
                .get(1)
                .and_then(ScriptValue::as_closure)
                .map(|c| host.make_event_callback(c));
            Ok(base.clickable_on_press(
                move |_| cb(Vec::new()),
                move |_| {
                    if let Some(ref on_click) = cb_click {
                        on_click(Vec::new());
                    }
                },
            ))
        }
    }
}

fn apply_scroll_modifier(
    host: &ComposeHost,
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Modifier, ScriptError> {
    let raw = args
        .first()
        .and_then(ScriptValue::as_opaque)
        .filter(|id| (id & TAG_MASK) == TAG_SCROLL)
        .ok_or_else(|| ScriptError::Runtime(format!("{name} expects remember_scroll_state()")))?;
    let scroll = host
        .store
        .borrow()
        .scrolls
        .get(tag_index(raw))
        .copied()
        .ok_or_else(|| ScriptError::Runtime("invalid scroll state handle".to_string()))?;
    let reverse = args.get(1).is_some_and(ScriptValue::is_truthy);
    if name == "vertical_scroll" {
        Ok(base.vertical_scroll(scroll, reverse))
    } else {
        Ok(base.horizontal_scroll(scroll, reverse))
    }
}

fn apply_draw_modifier(
    host: &ComposeHost,
    base: Modifier,
    name: &str,
    args: &[ScriptValue],
) -> Result<Modifier, ScriptError> {
    let cl = args
        .first()
        .and_then(ScriptValue::as_closure)
        .ok_or_else(|| ScriptError::Runtime(format!("{name} expects |c| closure")))?;
    let cb = host.make_draw_callback(cl);
    if name == "draw_behind" {
        Ok(base.draw_behind(move |scope| cb(scope)))
    } else {
        Ok(base.draw_with_content(move |scope| cb(scope)))
    }
}

fn apply_shader_effect(
    host: &ComposeHost,
    base: Modifier,
    args: &[ScriptValue],
    is_backdrop: bool,
) -> Result<Modifier, ScriptError> {
    let handle = args
        .first()
        .and_then(|v| host.arena.borrow().shader(v))
        .ok_or_else(|| {
            ScriptError::ShaderNotFound("expected Shader.find(name) handle".to_string())
        })?;
    let uniforms = extract_uniforms(args.get(1))?;
    let padding = match args.get(2) {
        Some(v) => Some(v.as_f32()?),
        None => None,
    };
    let effect = host
        .shaders
        .borrow()
        .instantiate_effect(handle, &uniforms, padding)?;
    let layer = if is_backdrop {
        GraphicsLayer {
            backdrop_effect: Some(effect),
            ..GraphicsLayer::DEFAULT
        }
    } else {
        GraphicsLayer {
            render_effect: Some(effect),
            ..GraphicsLayer::DEFAULT
        }
    };
    Ok(base.graphics_layer_value(layer))
}

fn extract_uniforms(arg: Option<&ScriptValue>) -> Result<Vec<f32>, ScriptError> {
    let Some(val) = arg else {
        return Ok(Vec::new());
    };
    match val {
        ScriptValue::Null => Ok(Vec::new()),
        ScriptValue::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(item.as_f32()?);
            }
            Ok(out)
        }
        _ => Err(ScriptError::InvalidShaderUniforms(
            "uniform argument must be a list of numbers".to_string(),
        )),
    }
}
