use std::io::Read;

use cranpose_ui_graphics::{Color, PathFillRule, StrokeCap, StrokeJoin, float::is_finite_positive};
use flate2::read::GzDecoder;
use serde_json::Value;

use super::{
    error::LottieError,
    model::{
        AnimColor, AnimFloats, AnimPath, AnimPosition, AnimScalar, AnimValue, AnimVec2, BezierPath,
        DashKind, GradientData, Keyframe, Layer, LayerKind, LottieDocument, PrecompAsset,
        ShapeItem, StrokeDash, StrokeStyle, Transform,
    },
};

const MAX_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024;
const MAX_NESTING_DEPTH: usize = 32;

pub(super) fn decode_bytes(bytes: &[u8]) -> Result<LottieDocument, LottieError> {
    if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        let mut decoder = GzDecoder::new(bytes).take(MAX_DECOMPRESSED_BYTES as u64 + 1);
        let mut out = Vec::new();
        decoder
            .read_to_end(&mut out)
            .map_err(|error| LottieError::Decompress(error.to_string()))?;
        if out.len() > MAX_DECOMPRESSED_BYTES {
            return Err(LottieError::DecompressedTooLarge {
                limit: MAX_DECOMPRESSED_BYTES,
            });
        }
        let json =
            std::str::from_utf8(&out).map_err(|error| LottieError::Parse(error.to_string()))?;
        return parse_json(json);
    }
    let json = std::str::from_utf8(bytes).map_err(|error| LottieError::Parse(error.to_string()))?;
    parse_json(json)
}

pub(super) fn parse_json(json: &str) -> Result<LottieDocument, LottieError> {
    let root: Value =
        serde_json::from_str(json).map_err(|error| LottieError::Parse(error.to_string()))?;
    let obj = root
        .as_object()
        .ok_or_else(|| LottieError::Parse("root JSON value must be an object".to_string()))?;

    let width = json_f32(obj.get("w")).unwrap_or(0.0);
    let height = json_f32(obj.get("h")).unwrap_or(0.0);
    if !is_finite_positive(width) || !is_finite_positive(height) {
        return Err(LottieError::InvalidDimensions);
    }

    let frame_rate = json_f32(obj.get("fr")).unwrap_or(60.0);
    let in_point = json_f32(obj.get("ip")).unwrap_or(0.0);
    let out_point = json_f32(obj.get("op")).unwrap_or(0.0);
    if !is_finite_positive(frame_rate)
        || !in_point.is_finite()
        || !out_point.is_finite()
        || out_point <= in_point
    {
        return Err(LottieError::InvalidFrameRange);
    }

    let precomps = parse_precomps(obj.get("assets"));
    let layers = parse_layers(obj.get("layers"));
    Ok(LottieDocument {
        width,
        height,
        frame_rate,
        in_point,
        out_point,
        layers,
        precomps,
    })
}

fn parse_precomps(value: Option<&Value>) -> Vec<PrecompAsset> {
    let Some(assets) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for asset in assets {
        let Some(id) = asset.get("id").and_then(Value::as_str) else {
            continue;
        };
        let Some(layers_val) = asset.get("layers") else {
            continue;
        };
        out.push(PrecompAsset {
            id: id.to_string(),
            layers: parse_layers(Some(layers_val)),
        });
    }
    out
}

fn parse_layers(value: Option<&Value>) -> Vec<Layer> {
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    items.iter().filter_map(parse_layer).collect()
}

fn parse_layer(value: &Value) -> Option<Layer> {
    let ty = value.get("ty").and_then(Value::as_i64)?;
    let kind = match ty {
        0 => {
            let ref_id = value
                .get("refId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            LayerKind::Precomp {
                ref_id,
                start_time: json_f32(value.get("st")).unwrap_or(0.0),
                stretch: json_f32(value.get("sr"))
                    .filter(|s| s.abs() > 1e-6)
                    .unwrap_or(1.0),
                time_remap: value.get("tm").map(|tm| parse_anim_scalar(Some(tm), 0.0)),
            }
        }
        1 => LayerKind::Solid {
            color: value
                .get("sc")
                .and_then(Value::as_str)
                .and_then(parse_hex_color)
                .unwrap_or(Color::TRANSPARENT),
            width: json_f32(value.get("sw")).unwrap_or(0.0),
            height: json_f32(value.get("sh")).unwrap_or(0.0),
        },
        3 => LayerKind::Null,
        4 => LayerKind::Shape {
            items: parse_shape_items(value.get("shapes"), 0),
        },
        _ => return None,
    };

    Some(Layer {
        index: value.get("ind").and_then(Value::as_i64),
        parent: value.get("parent").and_then(Value::as_i64),
        in_point: json_f32(value.get("ip")).unwrap_or(0.0),
        out_point: json_f32(value.get("op")).unwrap_or(0.0),
        hidden: value.get("hd").and_then(Value::as_bool).unwrap_or(false),
        transform: parse_transform(value.get("ks")),
        kind,
    })
}

fn parse_transform(value: Option<&Value>) -> Transform {
    let Some(obj) = value else {
        return Transform::default();
    };
    Transform {
        anchor: parse_anim_vec2(obj.get("a"), [0.0, 0.0]),
        position: parse_position(obj.get("p")),
        scale: parse_anim_vec2(obj.get("s"), [100.0, 100.0]),
        rotation: parse_anim_scalar(obj.get("r").or_else(|| obj.get("rz")), 0.0),
        opacity: parse_anim_scalar(obj.get("o"), 100.0),
        skew: parse_anim_scalar(obj.get("sk"), 0.0),
        skew_axis: parse_anim_scalar(obj.get("sa"), 0.0),
    }
}

fn parse_position(value: Option<&Value>) -> AnimPosition {
    let Some(obj) = value else {
        return AnimPosition::Combined(AnimValue::Static([0.0, 0.0]));
    };
    if obj.get("s").and_then(Value::as_bool).unwrap_or(false) {
        AnimPosition::Split {
            x: parse_anim_scalar(obj.get("x"), 0.0),
            y: parse_anim_scalar(obj.get("y"), 0.0),
        }
    } else {
        AnimPosition::Combined(parse_anim_vec2(Some(obj), [0.0, 0.0]))
    }
}

fn parse_shape_items(value: Option<&Value>, depth: usize) -> Vec<ShapeItem> {
    if depth >= MAX_NESTING_DEPTH {
        return Vec::new();
    }
    let Some(items) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| parse_shape_item(item, depth + 1))
        .collect()
}

fn parse_shape_item(value: &Value, depth: usize) -> Option<ShapeItem> {
    let ty = value.get("ty").and_then(Value::as_str)?;
    let hidden = value.get("hd").and_then(Value::as_bool).unwrap_or(false);
    match ty {
        "gr" => Some(ShapeItem::Group {
            items: parse_shape_items(value.get("it"), depth),
            hidden,
        }),
        "sh" => Some(ShapeItem::Path {
            shape: parse_anim_path(value.get("ks")),
            hidden,
        }),
        "rc" => Some(ShapeItem::Rect {
            position: parse_anim_vec2(value.get("p"), [0.0, 0.0]),
            size: parse_anim_vec2(value.get("s"), [0.0, 0.0]),
            radius: parse_anim_scalar(value.get("r"), 0.0),
            hidden,
        }),
        "el" => Some(ShapeItem::Ellipse {
            position: parse_anim_vec2(value.get("p"), [0.0, 0.0]),
            size: parse_anim_vec2(value.get("s"), [0.0, 0.0]),
            hidden,
        }),
        "sr" => Some(ShapeItem::Polystar {
            is_star: value.get("sy").and_then(Value::as_i64).unwrap_or(1) == 1,
            points: parse_anim_scalar(value.get("pt"), 5.0),
            position: parse_anim_vec2(value.get("p"), [0.0, 0.0]),
            rotation: parse_anim_scalar(value.get("r"), 0.0),
            outer_radius: parse_anim_scalar(value.get("or"), 0.0),
            inner_radius: parse_anim_scalar(value.get("ir"), 0.0),
            hidden,
        }),
        "fl" => Some(ShapeItem::Fill {
            color: parse_anim_color(value.get("c")),
            opacity: parse_anim_scalar(value.get("o"), 100.0),
            fill_rule: parse_fill_rule(value.get("r")),
            hidden,
        }),
        "gf" => Some(ShapeItem::GradientFill {
            gradient: parse_gradient(value),
            opacity: parse_anim_scalar(value.get("o"), 100.0),
            fill_rule: parse_fill_rule(value.get("r")),
            hidden,
        }),
        "st" => Some(ShapeItem::Stroke {
            color: parse_anim_color(value.get("c")),
            opacity: parse_anim_scalar(value.get("o"), 100.0),
            style: parse_stroke_style(value),
            hidden,
        }),
        "gs" => Some(ShapeItem::GradientStroke {
            gradient: parse_gradient(value),
            opacity: parse_anim_scalar(value.get("o"), 100.0),
            style: parse_stroke_style(value),
            hidden,
        }),
        "tm" => Some(ShapeItem::Trim {
            start: parse_anim_scalar(value.get("s"), 0.0),
            end: parse_anim_scalar(value.get("e"), 100.0),
            offset: parse_anim_scalar(value.get("o"), 0.0),
            simultaneous: value.get("m").and_then(Value::as_i64).unwrap_or(1) == 1,
            hidden,
        }),
        "rp" => Some(parse_repeater(value, hidden)),
        "tr" => Some(ShapeItem::Transform(parse_transform(Some(value)))),
        _ => None,
    }
}

fn parse_repeater(value: &Value, hidden: bool) -> ShapeItem {
    let tr = value.get("tr");
    ShapeItem::Repeater {
        copies: parse_anim_scalar(value.get("c"), 1.0),
        offset: parse_anim_scalar(value.get("o"), 0.0),
        transform: parse_transform(tr),
        start_opacity: parse_anim_scalar(tr.and_then(|t| t.get("so")), 100.0),
        end_opacity: parse_anim_scalar(tr.and_then(|t| t.get("eo")), 100.0),
        hidden,
    }
}

fn parse_stroke_style(value: &Value) -> StrokeStyle {
    let cap = match value.get("lc").and_then(Value::as_i64).unwrap_or(2) {
        1 => StrokeCap::Butt,
        3 => StrokeCap::Square,
        _ => StrokeCap::Round,
    };
    let join = match value.get("lj").and_then(Value::as_i64).unwrap_or(2) {
        1 => StrokeJoin::Miter,
        3 => StrokeJoin::Bevel,
        _ => StrokeJoin::Round,
    };
    let dashes = value
        .get("d")
        .and_then(Value::as_array)
        .map_or_default(|arr| {
            arr.iter()
                .filter_map(|entry| {
                    let kind = match entry.get("n").and_then(Value::as_str)? {
                        "d" => DashKind::Dash,
                        "g" => DashKind::Gap,
                        "o" => DashKind::Offset,
                        _ => return None,
                    };
                    Some(StrokeDash {
                        kind,
                        value: parse_anim_scalar(entry.get("v"), 0.0),
                    })
                })
                .collect()
        });

    StrokeStyle {
        width: parse_anim_scalar(value.get("w"), 1.0),
        cap,
        join,
        dashes,
    }
}

fn parse_gradient(value: &Value) -> GradientData {
    let radial = value.get("t").and_then(Value::as_i64).unwrap_or(1) == 2;
    let g_obj = value.get("g");
    let color_count = g_obj
        .and_then(|g| g.get("p"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let stops = parse_anim_floats(g_obj.and_then(|g| g.get("k")));
    GradientData {
        radial,
        start: parse_anim_vec2(value.get("s"), [0.0, 0.0]),
        end: parse_anim_vec2(value.get("e"), [0.0, 0.0]),
        color_count,
        stops,
    }
}

fn parse_fill_rule(value: Option<&Value>) -> PathFillRule {
    if value.and_then(Value::as_i64) == Some(2) {
        PathFillRule::EvenOdd
    } else {
        PathFillRule::NonZero
    }
}

fn is_animated_prop(obj: &Value) -> bool {
    if obj.get("a").and_then(Value::as_i64) == Some(1) {
        return true;
    }
    obj.get("k")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .is_some_and(|first| first.is_object() && first.get("t").is_some())
}

fn parse_anim<T: Clone>(
    value: Option<&Value>,
    default: T,
    decode: impl Fn(&Value) -> Option<T>,
) -> AnimValue<T> {
    let Some(obj) = value else {
        return AnimValue::Static(default);
    };
    let Some(k) = obj.get("k") else {
        return AnimValue::Static(decode(obj).unwrap_or(default));
    };
    if !is_animated_prop(obj) {
        return AnimValue::Static(decode(k).unwrap_or(default));
    }
    let Some(raw_kfs) = k.as_array() else {
        return AnimValue::Static(default);
    };
    let mut keyframes = Vec::with_capacity(raw_kfs.len());
    let mut last_val = default.clone();
    for raw in raw_kfs {
        let Some(time) = json_f32(raw.get("t")) else {
            continue;
        };
        let start = raw
            .get("s")
            .and_then(&decode)
            .unwrap_or_else(|| last_val.clone());
        let end = raw.get("e").and_then(&decode);
        last_val = end.clone().unwrap_or_else(|| start.clone());
        let hold = raw.get("h").and_then(Value::as_i64).unwrap_or(0) == 1;
        let out_tangent = parse_easing_point(raw.get("o"), [0.0, 0.0]);
        let in_tangent = parse_easing_point(raw.get("i"), [1.0, 1.0]);
        let spatial_out = raw.get("to").and_then(decode_vec2_raw);
        let spatial_in = raw.get("ti").and_then(decode_vec2_raw);
        keyframes.push(Keyframe {
            time,
            start,
            end,
            out_tangent,
            in_tangent,
            hold,
            spatial_out,
            spatial_in,
        });
    }
    if keyframes.is_empty() {
        AnimValue::Static(default)
    } else {
        AnimValue::Animated(keyframes)
    }
}

fn parse_easing_point(value: Option<&Value>, fallback: [f32; 2]) -> [f32; 2] {
    let Some(obj) = value else {
        return fallback;
    };
    let x = first_f32(obj.get("x"))
        .unwrap_or(fallback[0])
        .clamp(0.0, 1.0);
    let y = first_f32(obj.get("y")).unwrap_or(fallback[1]);
    [x, y]
}

fn parse_anim_scalar(value: Option<&Value>, default: f32) -> AnimScalar {
    parse_anim(value, default, |v| first_f32(Some(v)))
}

fn parse_anim_vec2(value: Option<&Value>, default: [f32; 2]) -> AnimVec2 {
    parse_anim(value, default, decode_vec2_raw)
}

fn parse_anim_color(value: Option<&Value>) -> AnimColor {
    parse_anim(value, [0.0, 0.0, 0.0, 1.0], decode_color_raw)
}

fn parse_anim_floats(value: Option<&Value>) -> AnimFloats {
    parse_anim(value, Vec::new(), decode_floats_raw)
}

fn parse_anim_path(value: Option<&Value>) -> AnimPath {
    parse_anim(value, BezierPath::default(), decode_bezier_path)
}

fn decode_vec2_raw(value: &Value) -> Option<[f32; 2]> {
    let arr = value.as_array()?;
    let x = json_f32(arr.first())?;
    let y = json_f32(arr.get(1)).unwrap_or(x);
    Some([x, y])
}

fn decode_color_raw(value: &Value) -> Option<[f32; 4]> {
    let arr = value.as_array()?;
    let mut r = json_f32(arr.first())?;
    let mut g = json_f32(arr.get(1))?;
    let mut b = json_f32(arr.get(2))?;
    let mut a = json_f32(arr.get(3)).unwrap_or(1.0);
    if r > 1.0 || g > 1.0 || b > 1.0 {
        r /= 255.0;
        g /= 255.0;
        b /= 255.0;
        if a > 1.0 {
            a /= 255.0;
        }
    }
    Some([
        r.clamp(0.0, 1.0),
        g.clamp(0.0, 1.0),
        b.clamp(0.0, 1.0),
        a.clamp(0.0, 1.0),
    ])
}

fn decode_floats_raw(value: &Value) -> Option<Vec<f32>> {
    let arr = value.as_array()?;
    Some(arr.iter().filter_map(|v| json_f32(Some(v))).collect())
}

fn decode_bezier_path(value: &Value) -> Option<BezierPath> {
    let obj = if let Some(arr) = value.as_array() {
        arr.first()?
    } else {
        value
    };
    let vertices = decode_point_list(obj.get("v"))?;
    let in_tangents = decode_point_list(obj.get("i")).unwrap_or_default();
    let out_tangents = decode_point_list(obj.get("o")).unwrap_or_default();
    let closed = obj.get("c").and_then(Value::as_bool).unwrap_or(false);
    Some(BezierPath {
        vertices,
        in_tangents,
        out_tangents,
        closed,
    })
}

fn decode_point_list(value: Option<&Value>) -> Option<Vec<[f32; 2]>> {
    let arr = value?.as_array()?;
    Some(arr.iter().filter_map(decode_vec2_raw).collect())
}

fn first_f32(value: Option<&Value>) -> Option<f32> {
    let v = value?;
    if let Some(n) = v.as_f64() {
        return Some(n as f32);
    }
    v.as_array().and_then(|arr| json_f32(arr.first()))
}

fn json_f32(value: Option<&Value>) -> Option<f32> {
    value.and_then(Value::as_f64).map(|n| n as f32)
}

fn parse_hex_color(hex: &str) -> Option<Color> {
    let raw = hex.strip_prefix('#').unwrap_or(hex);
    if raw.len() != 6 && raw.len() != 8 {
        return None;
    }
    let r = u8::from_str_radix(&raw[0..2], 16).ok()?;
    let g = u8::from_str_radix(&raw[2..4], 16).ok()?;
    let b = u8::from_str_radix(&raw[4..6], 16).ok()?;
    let a = if raw.len() == 8 {
        u8::from_str_radix(&raw[6..8], 16).ok()?
    } else {
        255
    };
    Some(Color::rgba(
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        f32::from(a) / 255.0,
    ))
}
