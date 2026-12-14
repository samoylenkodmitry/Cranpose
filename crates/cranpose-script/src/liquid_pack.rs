use cranpose_core::key;
use cranpose_liquid::{
    Glass, GlassButton, GlassButtonLabel, GlassButtonSpec, GlassSurface, LiquidCard, LiquidSlider,
    LiquidToggle,
};
use cranpose_ui::Modifier;

use crate::{
    control_pack::{ControlPack, ControlPackContext},
    error::ScriptError,
    value::{ScriptClosure, ScriptValue},
};

const LIQUID_CONTROLS: &[&str] = &[
    "GlassSurface",
    "LiquidCard",
    "GlassButton",
    "LiquidToggle",
    "LiquidSlider",
];

/// Precompiled `cranpose-liquid` control pack exposing glass containers and
/// interactive controls (`GlassSurface`, `LiquidCard`, `GlassButton`,
/// `LiquidToggle`, `LiquidSlider`) to live CranScript programs.
#[derive(Clone, Copy, Debug, Default)]
pub struct LiquidControlPack;

impl ControlPack for LiquidControlPack {
    fn control_names(&self) -> &[&str] {
        LIQUID_CONTROLS
    }

    fn invoke(&self, name: &str, ctx: &ControlPackContext<'_>) -> Result<ScriptValue, ScriptError> {
        match name {
            "GlassSurface" => compose_glass_surface(ctx),
            "LiquidCard" => compose_liquid_card(ctx),
            "GlassButton" => compose_glass_button(ctx),
            "LiquidToggle" => compose_liquid_toggle(ctx),
            "LiquidSlider" => compose_liquid_slider(ctx),
            _ => Err(ScriptError::UnknownControl(name.to_string())),
        }
    }
}

fn parse_container_pack_args(
    ctx: &ControlPackContext<'_>,
) -> (Modifier, Option<crate::ScriptContent>, u64) {
    let modifier = ctx
        .args()
        .iter()
        .find_map(|arg| ctx.modifier(arg))
        .unwrap_or_else(Modifier::empty);
    let content = ctx
        .args()
        .iter()
        .find_map(ScriptValue::as_closure)
        .map(|cl| ctx.content_composer(cl));
    (modifier, content, ctx.next_node_key())
}

fn parse_interactive_pack_args(
    ctx: &ControlPackContext<'_>,
) -> (Modifier, Option<crate::ScriptCallback>, u64) {
    let on_change = ctx
        .args()
        .iter()
        .find_map(ScriptValue::as_closure)
        .map(|cl| ctx.event_callback(cl));
    let modifier = ctx
        .args()
        .iter()
        .find_map(|arg| ctx.modifier(arg))
        .unwrap_or_else(Modifier::empty);
    (modifier, on_change, ctx.next_node_key())
}

fn compose_glass_surface(ctx: &ControlPackContext<'_>) -> Result<ScriptValue, ScriptError> {
    let (modifier, content, node_key) = parse_container_pack_args(ctx);
    key(node_key, move || {
        GlassSurface(modifier, Glass::default(), move || {
            if let Some(ref child) = content {
                child.compose();
            }
        });
    });
    Ok(ScriptValue::Null)
}

fn compose_liquid_card(ctx: &ControlPackContext<'_>) -> Result<ScriptValue, ScriptError> {
    let (modifier, content, node_key) = parse_container_pack_args(ctx);
    key(node_key, move || {
        LiquidCard(modifier, move || {
            if let Some(ref child) = content {
                child.compose();
            }
        });
    });
    Ok(ScriptValue::Null)
}

fn compose_glass_button(ctx: &ControlPackContext<'_>) -> Result<ScriptValue, ScriptError> {
    let mut closures: Vec<ScriptClosure> = Vec::new();
    let mut label: Option<String> = None;
    let mut modifier = Modifier::empty();
    let mut prominent = false;
    for arg in ctx.args() {
        if let Some(cl) = arg.as_closure() {
            closures.push(cl);
        } else if let Some(m) = ctx.modifier(arg) {
            modifier = m;
        } else if let Some(s) = arg.as_str() {
            label = Some(s.to_string());
        } else if let ScriptValue::Bool(flag) = arg {
            prominent = *flag;
        }
    }
    let on_click = closures.first().cloned().map(|cl| ctx.event_callback(cl));
    let content = closures.get(1).cloned().map(|cl| ctx.content_composer(cl));
    let node_key = ctx.next_node_key();
    key(node_key, move || {
        GlassButton(
            modifier,
            button_spec(prominent),
            move || {
                if let Some(ref cb) = on_click {
                    cb.invoke(Vec::new());
                }
            },
            move || {
                if let Some(ref child) = content {
                    child.compose();
                } else if let Some(ref lbl) = label {
                    GlassButtonLabel(lbl.clone().into(), button_spec(prominent));
                }
            },
        );
    });
    Ok(ScriptValue::Null)
}

fn button_spec(prominent: bool) -> GlassButtonSpec {
    if prominent {
        GlassButtonSpec::prominent()
    } else {
        GlassButtonSpec::glass()
    }
}

fn compose_liquid_toggle(ctx: &ControlPackContext<'_>) -> Result<ScriptValue, ScriptError> {
    let checked = ctx.args().first().is_some_and(ScriptValue::is_truthy);
    let (modifier, on_change, node_key) = parse_interactive_pack_args(ctx);
    key(node_key, move || {
        LiquidToggle(modifier, checked, move |next| {
            if let Some(ref handler) = on_change {
                handler.invoke(vec![ScriptValue::Bool(next)]);
            }
        });
    });
    Ok(ScriptValue::Null)
}

fn compose_liquid_slider(ctx: &ControlPackContext<'_>) -> Result<ScriptValue, ScriptError> {
    let value = ctx
        .args()
        .first()
        .and_then(|v| v.as_f32().ok())
        .unwrap_or(0.5);
    let (modifier, on_change, node_key) = parse_interactive_pack_args(ctx);
    key(node_key, move || {
        LiquidSlider(modifier, value, move |next| {
            if let Some(ref handler) = on_change {
                handler.invoke(vec![ScriptValue::Float(f64::from(next))]);
            }
        });
    });
    Ok(ScriptValue::Null)
}
