use std::{cell::Cell, rc::Rc};

use cranpose_core::key;
use cranpose_script::{
    ControlPack, ControlPackContext, MAX_SCRIPT_SHADER_UNIFORM_FLOATS, ScriptError, ScriptLimits,
    ScriptSession, ScriptValue, ScriptView,
};
use cranpose_testing::{
    PlacedSemanticsNode, create_headless_robot_test, placed_semantics_from_shell,
};
use cranpose_ui::{LayoutBox, Modifier, Text, measure_layout, run_test_composition};
use cranpose_ui_graphics::{RUNTIME_SHADER_PRELUDE_WGSL, RenderEffect, RuntimeShader, Size};

fn collect_texts(root: Option<&PlacedSemanticsNode>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(node) = root {
        node.visit(&mut |n| {
            if let Some(label) = &n.label {
                out.push(label.clone());
            }
        });
    }
    out
}

fn find_bounds_by_text(root: Option<&PlacedSemanticsNode>, target: &str) -> Option<(f32, f32)> {
    let mut found = None;
    if let Some(node) = root {
        node.visit(&mut |n| {
            if found.is_none() && n.label.as_deref() == Some(target) {
                let b = n.target_bounds();
                found = Some((b.x + b.width * 0.5, b.y + b.height * 0.5));
            }
        });
    }
    found
}

fn collect_effects(
    layout: &LayoutBox,
    render_effects: &mut Vec<RenderEffect>,
    backdrop_effects: &mut Vec<RenderEffect>,
) {
    if let Some(layer) = layout.node_data.modifier_slices().graphics_layer() {
        if let Some(effect) = &layer.render_effect {
            render_effects.push(effect.clone());
        }
        if let Some(effect) = &layer.backdrop_effect {
            backdrop_effects.push(effect.clone());
        }
    }
    for child in &layout.children {
        collect_effects(child, render_effects, backdrop_effects);
    }
}

fn test_runtime_shader() -> RuntimeShader {
    RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             let base = textureSampleLevel(input_texture, input_sampler, input.uv, 0.0);
             return base * vec4<f32>(u[0u].x, u[0u].y, u[0u].z, u[0u].w);
         }}"
    ))
}

#[test]
fn reactive_state_and_button_click_recompose_script_tree() {
    let session = ScriptSession::default();
    session
        .set_source(
            r#"
            fn App() {
                let count = remember(|| mutable_state(0));
                Column(Modifier.padding(16), Arrangement.spaced_by(12), || {
                    Text("Count: " + count.value);
                    Button("Increment", || {
                        count.set(count.value + 1);
                    });
                });
            }
            "#,
        )
        .expect("counter script validates and parses");

    let view_session = session.clone();
    let mut robot = create_headless_robot_test(400, 300, move || {
        ScriptView(view_session.clone());
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();

    let semantics = placed_semantics_from_shell(robot.shell_mut());
    let texts = collect_texts(semantics.as_ref());
    assert!(
        texts.iter().any(|t| t == "Count: 0"),
        "initial script composition must display Count: 0, saw {texts:?}"
    );
    let (bx, by) = find_bounds_by_text(semantics.as_ref(), "Increment")
        .expect("Increment button label must be placed in semantics");

    robot.mouse_move(bx, by);
    robot.mouse_down();
    robot.mouse_up();
    robot.wait_for_idle();

    let semantics_after = placed_semantics_from_shell(robot.shell_mut());
    let texts_after = collect_texts(semantics_after.as_ref());
    assert!(
        texts_after.iter().any(|t| t == "Count: 1"),
        "clicking Increment must recompose script state to Count: 1, saw {texts_after:?}"
    );
    assert_eq!(
        session.last_error(),
        None,
        "valid interactive script must record no runtime error"
    );
}

#[test]
fn static_control_check_rejects_unknown_control_and_step_budget_halts_infinite_loop() {
    let session = ScriptSession::new(ScriptLimits {
        frame_steps: 200,
        event_steps: 100,
        draw_steps: 100,
    });

    let unknown = session.set_source("fn App() { NonExistentControl(); }");
    assert_eq!(
        unknown,
        Err(ScriptError::UnknownControl(
            "NonExistentControl".to_string()
        )),
        "static constructor check must reject unknown PascalCase controls before execution"
    );

    session
        .set_source("fn App() { let x = 0; while true { x += 1; } }")
        .expect("loop script passes syntax and control checks");

    let view_session = session.clone();
    let _composition = run_test_composition(move || {
        ScriptView(view_session.clone());
    });
    assert_eq!(
        session.last_error(),
        Some(ScriptError::StepLimitExceeded { limit: 200 }),
        "infinite loop must halt cleanly at the configured 200-step frame budget"
    );
}

struct BadgeControlPack {
    invocations: Rc<Cell<usize>>,
}

impl ControlPack for BadgeControlPack {
    fn control_names(&self) -> &[&str] {
        &["HostBadge"]
    }

    fn invoke(&self, name: &str, ctx: &ControlPackContext<'_>) -> Result<ScriptValue, ScriptError> {
        if name != "HostBadge" {
            return Err(ScriptError::UnknownControl(name.to_string()));
        }
        self.invocations.set(self.invocations.get() + 1);
        let label = ctx.args().first().map_or_default(ScriptValue::to_display);
        let modifier = ctx
            .args()
            .iter()
            .find_map(|arg| ctx.modifier(arg))
            .unwrap_or_else(Modifier::empty);
        let on_tap = ctx
            .args()
            .iter()
            .find_map(ScriptValue::as_closure)
            .map(|cl| ctx.event_callback(cl));
        let node_key = ctx.next_node_key();
        key(node_key, move || {
            let cb = on_tap.clone();
            Text(
                format!("PACK:{label}"),
                modifier.clickable(move |_| {
                    if let Some(ref handler) = cb {
                        handler.invoke(Vec::new());
                    }
                }),
                cranpose_text::TextStyle::default(),
            );
        });
        Ok(ScriptValue::Null)
    }
}

#[test]
fn custom_control_pack_extends_validation_and_composes_interactive_widgets() {
    let session = ScriptSession::default();
    let script = r#"
        fn App() {
            let taps = remember(|| mutable_state(0));
            Column(Modifier.padding(12), || {
                HostBadge("Taps=" + taps.value, Modifier.padding(8), || {
                    taps.set(taps.value + 1);
                });
            });
        }
    "#;

    assert_eq!(
        session.check_source(script).err(),
        Some(ScriptError::UnknownControl("HostBadge".to_string())),
        "unregistered pack control must fail static check"
    );

    let invocations = Rc::new(Cell::new(0));
    session.register_control_pack(BadgeControlPack {
        invocations: Rc::clone(&invocations),
    });
    session
        .set_source(script)
        .expect("script using registered ControlPack passes validation");

    let mut robot = create_headless_robot_test(400, 300, move || {
        ScriptView(session.clone());
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    assert!(
        invocations.get() >= 1,
        "HostBadge pack must be invoked during composition"
    );

    let semantics = placed_semantics_from_shell(robot.shell_mut());
    let (bx, by) = find_bounds_by_text(semantics.as_ref(), "PACK:Taps=0")
        .expect("HostBadge must compose PACK:Taps=0");
    robot.mouse_move(bx, by);
    robot.mouse_down();
    robot.mouse_up();
    robot.wait_for_idle();

    let semantics_after = placed_semantics_from_shell(robot.shell_mut());
    assert!(
        find_bounds_by_text(semantics_after.as_ref(), "PACK:Taps=1").is_some(),
        "clicking HostBadge must invoke its script callback and recompose PACK:Taps=1"
    );
}

#[test]
fn dynamic_shader_handles_bind_render_and_backdrop_effects() {
    let session = ScriptSession::default();
    let shader = test_runtime_shader();
    let expected_hash = shader.source_hash();
    let _handle = session.register_shader("tint", shader);

    session
        .set_source(
            r#"
            fn App() {
                let sh = Shader.find("tint");
                Column(|| {
                    Box(Modifier.size(80, 40).render_effect(sh, [0.25, 0.5, 0.75, 1.0]), || {});
                    Box(Modifier.size(80, 40).backdrop_effect(sh, [0.5], 12.0), || {});
                });
            }
            "#,
        )
        .expect("shader handle script validates");

    let view_session = session.clone();
    let composition = run_test_composition(move || {
        ScriptView(view_session.clone());
    });
    assert_eq!(
        session.last_error(),
        None,
        "valid dynamic shader binding must succeed without error"
    );
    let root = composition.root().expect("root node created");
    let runtime_handle = composition.runtime_handle();
    let applier = composition.applier_handle();
    applier.borrow().set_runtime_handle(runtime_handle);
    let measured =
        measure_layout(&applier, root, Size::new(300.0, 200.0)).expect("layout measures cleanly");
    applier.borrow().clear_runtime_handle();

    let tree = measured.layout_tree().expect("layout tree exists");
    let mut render_effects = Vec::new();
    let mut backdrop_effects = Vec::new();
    collect_effects(tree.root(), &mut render_effects, &mut backdrop_effects);

    assert_eq!(
        render_effects.len(),
        1,
        "script must attach exactly one GraphicsLayer render_effect"
    );
    assert_eq!(
        backdrop_effects.len(),
        1,
        "script must attach exactly one GraphicsLayer backdrop_effect"
    );
    match &render_effects[0] {
        RenderEffect::Shader { shader } => {
            assert_eq!(
                shader.source_hash(),
                expected_hash,
                "render_effect must resolve to the host-registered shader template"
            );
            assert_eq!(
                shader.uniforms(),
                &[0.25, 0.5, 0.75, 1.0],
                "render_effect must carry the script-supplied uniform values"
            );
        }
        other => panic!("expected RenderEffect::Shader, got {other:?}"),
    }
    match &backdrop_effects[0] {
        RenderEffect::Shader { shader } => {
            assert_eq!(
                shader.source_hash(),
                expected_hash,
                "backdrop_effect must resolve to the host-registered shader template"
            );
            assert!(
                (shader.input_padding() - 12.0).abs() < 1e-4,
                "backdrop_effect must carry the requested 12.0 px input padding"
            );
        }
        other => panic!("expected RenderEffect::Shader, got {other:?}"),
    }
}

#[test]
fn shader_handles_enforce_session_isolation_and_uniform_cap() {
    let session = ScriptSession::default();
    let handle = session.register_shader("tint", test_runtime_shader());

    // Sessions stay isolated: a second session cannot access `tint` or its handle.
    let isolated = ScriptSession::default();
    isolated
        .set_source(format!(
            "fn App() {{ let sh = Shader.handle({}); Box(Modifier.render_effect(sh), || {{}}); }}",
            handle.0
        ))
        .expect("handle lookup syntax is valid");
    let isolated_view = isolated.clone();
    drop(run_test_composition(move || {
        ScriptView(isolated_view.clone());
    }));
    assert!(
        matches!(isolated.last_error(), Some(ScriptError::ShaderNotFound(_))),
        "unregistered shader handle in another session must fail with ShaderNotFound, got {:?}",
        isolated.last_error()
    );

    // Oversized uniform list (> 64 floats) must be rejected cleanly.
    let too_many = vec!["1.0"; MAX_SCRIPT_SHADER_UNIFORM_FLOATS + 1].join(", ");
    session
        .set_source(format!(
            r#"fn App() {{ let sh = Shader.find("tint"); Box(Modifier.render_effect(sh, [{too_many}]), || {{}}); }}"#
        ))
        .expect("oversized uniform script parses");
    let over_view = session.clone();
    drop(run_test_composition(move || {
        ScriptView(over_view.clone());
    }));
    assert!(
        matches!(
            session.last_error(),
            Some(ScriptError::InvalidShaderUniforms(_))
        ),
        "uniform list over 64 floats must be rejected with InvalidShaderUniforms, got {:?}",
        session.last_error()
    );
}

#[cfg(feature = "liquid")]
#[test]
fn liquid_control_pack_composes_and_clicks_precompiled_glass_controls() {
    use cranpose_liquid::{LiquidTheme, LiquidThemeSpec};
    use cranpose_script::LiquidControlPack;

    let session = ScriptSession::default();
    session.register_control_pack(LiquidControlPack);
    session
        .set_source(
            r#"
            fn App() {
                let clicks = remember(|| mutable_state(0));
                let enabled = remember(|| mutable_state(false));
                LiquidCard(Modifier.padding(12), || {
                    Column(Modifier.padding(8), Arrangement.spaced_by(8), || {
                        Text("Liquid=" + clicks.value);
                        GlassSurface(Modifier.padding(6), || {
                            GlassButton("Boost", true, || {
                                clicks.set(clicks.value + 1);
                            });
                        });
                        LiquidToggle(enabled.value, |v| { enabled.set(v); });
                        LiquidSlider(0.5, |v| { let _ = v; });
                    });
                });
            }
            "#,
        )
        .expect("liquid control pack script validates");

    let view_session = session.clone();
    let mut robot = create_headless_robot_test(400, 320, move || {
        let s = view_session.clone();
        LiquidTheme(LiquidThemeSpec::default(), move || {
            ScriptView(s);
        });
    });
    robot.shell_mut().set_semantics_enabled(true);
    robot.wait_for_idle();
    assert_eq!(
        session.last_error(),
        None,
        "LiquidControlPack script must compose without error"
    );

    let semantics = placed_semantics_from_shell(robot.shell_mut());
    let (bx, by) = find_bounds_by_text(semantics.as_ref(), "Boost")
        .expect("GlassButton label Boost must exist in placed semantics");
    robot.mouse_move(bx, by);
    robot.mouse_down();
    robot.mouse_up();
    robot.wait_for_idle();

    let semantics_after = placed_semantics_from_shell(robot.shell_mut());
    assert!(
        find_bounds_by_text(semantics_after.as_ref(), "Liquid=1").is_some(),
        "clicking precompiled GlassButton must increment script state to Liquid=1"
    );
}

#[test]
fn canvas_draw_scope_and_color_helpers_execute_cleanly() {
    let session = ScriptSession::default();
    session
        .set_source(
            r##"
            fn App() {
                let bg = Color.hex("#1e293b");
                let grad = Brush.linear([Color.cyan, Color.violet]);
                let title_style = TextStyle(18, Color.white, "bold");
                Column(Modifier.fill_max_size().background(bg).padding(10), || {
                    Text("Canvas Demo", title_style);
                    Canvas(Modifier.size(200, 100), |c| {
                        c.round_rect(4, 4, c.width() - 8, c.height() - 8, 8, grad);
                        c.circle(50, 50, 16, Color.amber.alpha(0.8));
                        c.line(10, 80, 180, 80, 2, Color.emerald);
                    });
                });
            }
            "##,
        )
        .expect("canvas demo script validates");

    let view_session = session.clone();
    let mut robot = create_headless_robot_test(320, 240, move || {
        ScriptView(view_session.clone());
    });
    robot.wait_for_idle();
    assert_eq!(
        session.last_error(),
        None,
        "canvas draw demo must execute with zero errors"
    );
}
