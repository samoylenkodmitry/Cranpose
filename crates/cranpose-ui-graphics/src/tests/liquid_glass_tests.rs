use super::*;
use crate::{LiquidLoupeSpec, liquid_loupe_effect};

#[test]
fn a_content_mask_declares_it_preserves_transparency() {
    let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    let RenderEffect::Shader { shader: backdrop } = liquid_glass_runtime_effect(shader.clone())
    else {
        panic!("a glass without an edge lens is one shader");
    };
    assert!(!backdrop.preserves_transparency());
    shader.set_float(112, 1.0);
    let RenderEffect::Shader { shader: mask } = liquid_glass_runtime_effect(shader) else {
        panic!("a content mask is one shader");
    };
    assert!(mask.preserves_transparency());
}

fn rect() -> LiquidGlassRect {
    LiquidGlassRect {
        left: 100.0,
        top: 50.0,
        width: 200.0,
        height: 100.0,
        tint_color: Color(0.5, 0.5, 1.0, 0.1),
    }
}

fn shader_lines_reading(slot: usize) -> Vec<&'static str> {
    let component = ["x", "y", "z", "w"][slot % 4];
    let needles = [
        format!("get_float({slot}u)"),
        format!("get_vec2({slot}u)"),
        format!("u[{}].{component}", slot / 4),
    ];
    LIQUID_GLASS_WGSL
        .lines()
        .filter(|line| needles.iter().any(|needle| line.contains(needle)))
        .collect()
}

#[test]
fn every_specialization_flag_is_a_shader_override_and_guards_all_of_its_slot_reads() {
    for specialization in LIQUID_GLASS_SPECIALIZATIONS {
        let declaration = format!("override {}: bool = false;", specialization.flag);
        assert!(
            LIQUID_GLASS_WGSL.contains(&declaration),
            "`{declaration}` missing from liquid_glass.wgsl"
        );
        let mut guarded_reads = 0;
        for slot in specialization.slots {
            for line in shader_lines_reading(*slot) {
                assert!(
                    line.contains(specialization.flag),
                    "slot {slot} is read outside its `{}` guard: `{}`",
                    specialization.flag,
                    line.trim()
                );
                guarded_reads += 1;
            }
        }
        assert!(
            guarded_reads > 0 || specialization.slots.is_empty(),
            "`{}` guards no uniform read; the flag would fold nothing",
            specialization.flag
        );
    }
    let declared: Vec<&str> = LIQUID_GLASS_WGSL
        .lines()
        .filter_map(|line| line.strip_prefix("override "))
        .filter(|rest| rest.contains(": bool"))
        .filter_map(|rest| rest.split(':').next())
        .collect();
    for flag in &declared {
        assert!(
            LIQUID_GLASS_SPECIALIZATIONS
                .iter()
                .any(|specialization| specialization.flag == *flag),
            "shader override `{flag}` is missing from LIQUID_GLASS_SPECIALIZATIONS, so \
             nothing ever raises it"
        );
    }
    assert_eq!(declared.len(), LIQUID_GLASS_SPECIALIZATIONS.len());
}

/// The flags a material's uniforms fold, whatever the platform folds.
fn raised_flags(effect: &RenderEffect) -> Vec<&'static str> {
    let RenderEffect::Shader { shader } = effect else {
        panic!("liquid glass must be one runtime shader");
    };
    let mut shader = (**shader).clone();
    specialize_liquid_glass_with_folds(&mut shader, true);
    shader
        .overrides()
        .iter()
        .map(|(flag, _)| *flag)
        .filter(|flag| {
            LIQUID_GLASS_SPECIALIZATIONS
                .iter()
                .any(|specialization| specialization.flag == *flag)
        })
        .collect()
}

#[test]
fn a_folded_material_pins_its_optical_stage_and_an_unfolded_one_reads_it() {
    let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    for stage in 0..=3u8 {
        shader.set_float(GLASS_OPTICAL_STAGE_UNIFORM, f32::from(stage));
        specialize_liquid_glass_with_folds(&mut shader, true);
        assert!(
            shader
                .overrides()
                .contains(&(GLASS_OPTICAL_STAGE_OVERRIDE, f64::from(stage))),
            "stage {stage}: {:?}",
            shader.overrides()
        );
        specialize_liquid_glass_with_folds(&mut shader, false);
        assert!(
            !shader
                .overrides()
                .iter()
                .any(|(name, _)| *name == GLASS_OPTICAL_STAGE_OVERRIDE)
        );
    }
}

#[test]
fn glass_substrates_refresh_for_frost_tone_and_pane_combinations() {
    for folds in [false, true] {
        let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
        for radius in [0.0, 8.0, 24.0, 0.0] {
            for frost in [false, true] {
                for tone in [false, true] {
                    shader.set_float(GLASS_PANE_BLEND_UNIFORM, radius);
                    shader.set_float(GLASS_ADAPTIVE_FROST_UNIFORM, f32::from(frost));
                    shader.set_float(GLASS_ADAPTIVE_TONE_UNIFORM, f32::from(tone));
                    specialize_liquid_glass_with_folds(&mut shader, folds);
                    let mut expected = Vec::new();
                    if frost {
                        expected.push(SubstrateSpec::Blur {
                            radius_px: GLASS_ADAPTIVE_NEIGHBOURHOOD_DP,
                        });
                    }
                    if tone {
                        expected.push(SubstrateSpec::Mean);
                    }
                    if radius > 0.0 {
                        expected.push(SubstrateSpec::Blur { radius_px: radius });
                    }
                    assert_eq!(shader.substrates(), expected);
                }
            }
        }
    }
}

#[test]
fn a_resting_glass_keeps_its_substrate_declaration() {
    let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    shader.set_float(GLASS_ADAPTIVE_FROST_UNIFORM, 0.42);
    shader.set_float(GLASS_EFFECT_DENSITY_UNIFORM, 2.0);
    shader.set_float(GLASS_ACTIVITY_UNIFORM, 0.0);
    specialize_liquid_glass_with_folds(&mut shader, true);
    assert_eq!(
        shader.substrates().len(),
        1,
        "the declaration sets the capture geometry, which must not follow activity"
    );
}

#[test]
fn edge_lens_stages_preserve_intermediate_images_and_final_support() {
    fn shaders(effect: &RenderEffect) -> Vec<&RuntimeShader> {
        match effect {
            RenderEffect::Shader { shader } => vec![shader],
            RenderEffect::Chain { first, second } => {
                let mut passes = shaders(first);
                passes.extend(shaders(second));
                passes
            }
            _ => panic!("glass must contain shader stages"),
        }
    }
    let support = Rect {
        x: -2.0,
        y: -3.0,
        width: 120.0,
        height: 80.0,
    };
    for activity in [0.0, 0.5, 1.0] {
        let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
        shader.set_float(GLASS_REFRACTION_MODE_UNIFORM, 2.0);
        shader.set_float(GLASS_ACTIVITY_UNIFORM, activity);
        set_glass_optical_projection(&mut shader, (1.2, 1.2));
        shader.set_input_padding(30.0);
        shader.set_output_padding(8.0);
        shader.set_output_support(Some(support));
        let effect = liquid_glass_runtime_effect(shader.clone());
        let passes = shaders(&effect);
        assert_eq!(passes.len(), 3);
        for (index, pass) in passes.iter().enumerate() {
            assert_eq!(
                pass.uniforms()[GLASS_OPTICAL_STAGE_UNIFORM],
                (index + 1) as f32
            );
            assert_eq!(pass.uniforms()[GLASS_ACTIVITY_UNIFORM], activity);
            assert!(pass.batched_source());
            assert_eq!(pass.input_padding(), 30.0);
            if index < 2 {
                assert_eq!(pass.output_support(), None);
                assert_eq!(pass.output_padding(), 0.0);
            } else {
                assert_eq!(pass.output_support(), Some(support));
                assert_eq!(pass.output_padding(), 8.0);
            }
        }
        for (mode, mask, stage) in [
            (0.0, 0.0, 0.0),
            (1.0, 0.0, 0.0),
            (2.0, 1.0, 0.0),
            (2.0, 0.0, 1.0),
            (2.0, 0.0, 2.0),
            (2.0, 0.0, 3.0),
        ] {
            let mut single = shader.clone();
            single.set_float(GLASS_REFRACTION_MODE_UNIFORM, mode);
            single.set_float(112, mask);
            single.set_float(GLASS_OPTICAL_STAGE_UNIFORM, stage);
            let effect = liquid_glass_runtime_effect(single);
            let passes = shaders(&effect);
            assert_eq!(passes.len(), 1);
            assert_eq!(passes[0].uniforms()[GLASS_OPTICAL_STAGE_UNIFORM], stage);
        }
    }
}

#[test]
fn cached_glass_specialization_tracks_flags_and_substrate_radius() {
    let mut template = RuntimeShader::new(LIQUID_GLASS_WGSL);
    template.set_override("CALLER", 7.0);
    specialize_liquid_glass_with_folds(&mut template, true);
    for (activity, frost, density, rim) in [
        (1.0, 0.5, 1.0, 0.0),
        (1.0, 0.5, 2.0, 0.0),
        (0.0, 0.5, 2.0, 1.0),
        (0.5, 0.0, 3.0, 0.0),
        (1.0, 0.5, 1.0, 0.0),
    ] {
        for _ in 0..2 {
            let mut shader = template.clone();
            shader.set_float(GLASS_ACTIVITY_UNIFORM, activity);
            shader.set_float(GLASS_ADAPTIVE_FROST_UNIFORM, frost);
            shader.set_float(GLASS_EFFECT_DENSITY_UNIFORM, density);
            shader.set_float(GLASS_RIM_STYLE_UNIFORM, rim);
            specialize_liquid_glass_with_folds(&mut shader, true);
            for (flag, raised) in [
                ("GLASS_ADAPTIVE_FROST_OFF", frost <= 0.0),
                ("GLASS_RIM_STYLE_OFF", rim <= 0.0),
            ] {
                assert_eq!(shader.overrides().contains(&(flag, 1.0)), raised, "{flag}");
            }
            let substrate = (frost > 0.0).then_some(SubstrateSpec::Blur {
                radius_px: GLASS_ADAPTIVE_NEIGHBOURHOOD_DP * density,
            });
            assert_eq!(shader.substrates(), substrate.as_slice());
            assert!(shader.overrides().contains(&("CALLER", 7.0)));
            assert_eq!(shader.uniforms()[GLASS_EFFECT_DENSITY_UNIFORM], density);
        }
    }
    assert!(template.substrates().is_empty());
    assert!(
        template
            .overrides()
            .contains(&("GLASS_ADAPTIVE_FROST_OFF", 1.0))
    );
}

/// A material that animates keeps one pipeline while it moves.
///
/// A fold on a value an animation passes through would give every frame
/// of a press its own `override` set, each a backend compile.
/// `GLASS_FULL_TRANSMISSION` was that, and touching a liquid tab built
/// four pipelines in half a second, so transmission carries no fold. Full
/// activity is where a press ends and where a still material rests: its
/// set is the second and last one a press asks for. It compiles on the
/// background compiler while the byte-identical general pipeline draws,
/// and it saves the fully active glass 21 of its 53 registers on
/// Mali-G76, the occupancy that glass is bound by.
#[test]
fn animating_a_material_asks_for_its_partial_and_its_full_activity_sets_only() {
    let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    let mut sets: Vec<Vec<(&'static str, f64)>> = Vec::new();
    for step in 0..=40u16 {
        let value = f32::from(step) / 40.0;
        shader.set_float(GLASS_ACTIVITY_UNIFORM, value);
        shader.set_float(GLASS_TRANSMISSION_REFRACTION_UNIFORM, value);
        specialize_liquid_glass_with_folds(&mut shader, true);
        let set = shader.overrides().to_vec();
        let full = set.contains(&("GLASS_PARTIAL_ACTIVITY_OFF", 1.0));
        assert_eq!(full, step == 40, "activity {value} folded as full: {full}");
        if !sets.contains(&set) {
            sets.push(set);
        }
    }
    assert_eq!(
        sets.len(),
        2,
        "one press walks through {} override sets, each a pipeline the backend compiles: \
         {sets:?}",
        sets.len()
    );
}

#[test]
fn a_glass_stretches_and_moves_its_zoom_center_within_one_program() {
    let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    specialize_liquid_glass_with_folds(&mut shader, true);
    let resting = shader.overrides().to_vec();
    for (projection, zoom_center) in [((1.0, 1.0), 0.0), ((1.12, 0.94), 0.0), ((1.0, 1.0), 6.0)] {
        set_glass_optical_projection(&mut shader, projection);
        shader.set_float2(GLASS_OPTICAL_ZOOM_ANCHOR_UNIFORM, zoom_center, 0.0);
        specialize_liquid_glass_with_folds(&mut shader, true);
        assert_eq!(
            shader.overrides(),
            resting,
            "projection {projection:?}, zoom center {zoom_center}"
        );
    }
}

#[test]
fn a_plain_pane_raises_every_flag() {
    let flags = raised_flags(&liquid_glass_effect(
        &rect(),
        &LiquidGlassSpec::default(),
        800.0,
        600.0,
    ));
    let every_flag: Vec<&str> = LIQUID_GLASS_SPECIALIZATIONS
        .iter()
        .map(|specialization| specialization.flag)
        .collect();
    let mut sorted = every_flag.clone();
    sorted.sort_unstable();
    assert_eq!(
        flags, sorted,
        "a plain pane uses no optional feature, so every flag folds"
    );
}

#[test]
fn respecializing_mutated_uniforms_matches_fresh_shader_and_preserves_caller_override() {
    let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
    shader.set_override("CALLER_OVERRIDE", 7.0);
    specialize_liquid_glass_with_folds(&mut shader, true);
    shader.set_float(GLASS_RIM_STYLE_UNIFORM, 1.0);
    specialize_liquid_glass_with_folds(&mut shader, true);

    let mut fresh = RuntimeShader::new(LIQUID_GLASS_WGSL);
    fresh.set_override("CALLER_OVERRIDE", 7.0);
    fresh.set_float(GLASS_RIM_STYLE_UNIFORM, 1.0);
    specialize_liquid_glass_with_folds(&mut fresh, true);
    assert_eq!(shader.overrides(), fresh.overrides());
    assert_eq!(shader.overrides_hash(), fresh.overrides_hash());
    assert!(shader.overrides().contains(&("CALLER_OVERRIDE", 7.0)));

    shader.set_float(GLASS_RIM_STYLE_UNIFORM, 0.0);
    specialize_liquid_glass_with_folds(&mut shader, true);
    let mut inactive = RuntimeShader::new(LIQUID_GLASS_WGSL);
    inactive.set_override("CALLER_OVERRIDE", 7.0);
    specialize_liquid_glass_with_folds(&mut inactive, true);
    assert_eq!(shader.overrides(), inactive.overrides());
    assert_eq!(shader.overrides_hash(), inactive.overrides_hash());
    assert!(shader.overrides().contains(&("CALLER_OVERRIDE", 7.0)));
}

#[test]
fn every_setter_on_an_unfolded_glass_shader_retires_its_large_draw_specialization() {
    type Request = fn(&mut RuntimeShader);
    // Each setter both with a new value and with the value the shader's own
    // specialization already holds, which the large draws may not.
    let requests: [(&str, Request); 8] = [
        ("set_override new", |shader| {
            shader.set_override("CALLER", 1.0);
        }),
        ("set_override held", |shader| {
            shader.set_override("GLASS_INTERIOR_GUARD", 1.0);
        }),
        ("clear_override held", |shader| {
            assert!(shader.clear_override("GLASS_INTERIOR_GUARD"));
        }),
        ("clear_override absent", |shader| {
            assert!(!shader.clear_override("CALLER"));
        }),
        ("set_substrates new", |shader| {
            shader.set_substrates(&[SubstrateSpec::Blur { radius_px: 3.5 }]);
        }),
        ("set_substrates held", |shader| {
            let held: Vec<SubstrateSpec> = shader.substrates().to_vec();
            shader.set_substrates(&held);
        }),
        ("set_specialization_exact new", |shader| {
            let exact = shader.specialization_exact();
            shader.set_specialization_exact(!exact);
        }),
        ("set_specialization_exact held", |shader| {
            shader.set_specialization_exact(shader.specialization_exact());
        }),
    ];
    for (setter, change) in requests {
        let mut shader = RuntimeShader::new(LIQUID_GLASS_WGSL);
        specialize_liquid_glass_with_folds(&mut shader, false);
        let large = shader.draw_specialization(u64::MAX);
        assert_ne!(
            large.overrides_hash(),
            shader.draw_specialization(0).overrides_hash(),
            "an unfolded material folds its large draws"
        );

        change(&mut shader);
        let large = shader.draw_specialization(u64::MAX);
        let own = shader.draw_specialization(0);
        assert_eq!(large.overrides(), shader.overrides(), "{setter}");
        assert_eq!(large.overrides_hash(), own.overrides_hash(), "{setter}");
        assert_eq!(large.exact(), shader.specialization_exact(), "{setter}");

        specialize_liquid_glass_with_folds(&mut shader, false);
        assert_ne!(
            shader.draw_specialization(u64::MAX).overrides_hash(),
            shader.draw_specialization(0).overrides_hash(),
            "respecializing after {setter} folds the large draws again"
        );
    }
}

#[test]
fn a_blurred_dispersive_loupe_keeps_its_features_live() {
    let flags = raised_flags(&liquid_loupe_effect(
        (200.0, 120.0),
        &LiquidLoupeSpec::default(),
    ));
    for live in ["GLASS_LOUPE_OFF", "GLASS_DISPERSION_OFF"] {
        assert!(
            !flags.contains(&live),
            "{live} must stay live for a loupe: {flags:?}"
        );
    }
    assert!(flags.contains(&"GLASS_FOLD_OFF"));
    assert!(flags.contains(&"GLASS_SCENE_SHAPES_OFF"));

    let blurred = liquid_glass_effect(
        &rect(),
        &LiquidGlassSpec {
            blur_radius: 1.5,
            ..LiquidGlassSpec::default()
        },
        800.0,
        600.0,
    );
    assert!(
        !raised_flags(&blurred).contains(&"GLASS_OPTICAL_BLUR_OFF"),
        "an optical blur radius keeps the wcKSRD footprint live"
    );
}

#[test]
fn liquid_glass_spec_defaults_match_wcksrd() {
    let spec = LiquidGlassSpec::default();
    assert_eq!(spec.corner_radius, 28.0);
    assert_eq!(spec.refraction_depth, 0.34);
    assert_eq!(spec.refraction_curve, 0.25);
    assert_eq!(spec.blur_radius, 0.0);
    assert_eq!(spec.saturation, 1.0);
    assert_eq!(spec.lift, 0.0);
    assert_eq!(spec.contrast, 1.0);
    assert_eq!(spec.meniscus_absorption, 1.0);
}

#[test]
fn liquid_glass_effect_packs_the_single_optical_program() {
    let spec = LiquidGlassSpec {
        refraction_depth: 0.72,
        refraction_curve: 0.8,
        blur_radius: 6.0,
        saturation: 1.6,
        lift: 0.12,
        contrast: 1.05,
        meniscus_absorption: 0.3,
        dither: 1.0,
        ..LiquidGlassSpec::default()
    };
    let RenderEffect::Shader { shader } = liquid_glass_effect(&rect(), &spec, 800.0, 600.0) else {
        panic!("liquid glass must be one runtime shader");
    };
    let uniforms = shader.uniforms();
    assert_eq!(&uniforms[0..6], &[800.0, 600.0, 200.0, 100.0, 200.0, 100.0]);
    assert_eq!(uniforms[9], 0.72);
    assert_eq!(uniforms[GLASS_REFRACTION_CURVE_UNIFORM], 0.8);
    assert_eq!(uniforms[GLASS_TRANSMISSION_REFRACTION_UNIFORM], 1.0);
    assert_eq!(uniforms[GLASS_EFFECT_DENSITY_UNIFORM], 1.0);
    assert_eq!(uniforms[GLASS_MENISCUS_ABSORPTION_UNIFORM], 0.3);
    assert_eq!(uniforms[18], 1.6);
    assert_eq!(uniforms[20], 0.12);
    assert_eq!(uniforms[21], 1.0);
    assert_eq!(uniforms[24], 1.05);
    assert_eq!(uniforms[GLASS_BLUR_RADIUS_UNIFORM], 6.0);
    assert_eq!(shader.input_padding(), 6.0);
}

#[test]
fn refraction_depth_is_clamped_at_the_shader_boundary() {
    for (input, expected) in [(-1.0, 0.0), (0.8, 0.8), (3.0, 2.0)] {
        let spec = LiquidGlassSpec {
            refraction_depth: input,
            ..LiquidGlassSpec::default()
        };
        let RenderEffect::Shader { shader } = liquid_glass_effect(&rect(), &spec, 800.0, 600.0)
        else {
            panic!("liquid glass must be one runtime shader");
        };
        assert_eq!(shader.uniforms()[9], expected);
    }
}

#[test]
fn refraction_curve_is_clamped_at_the_shader_boundary() {
    for (input, expected) in [(-1.0, 0.05), (0.8, 0.8), (3.0, 1.0)] {
        let spec = LiquidGlassSpec {
            refraction_curve: input,
            ..LiquidGlassSpec::default()
        };
        let RenderEffect::Shader { shader } = liquid_glass_effect(&rect(), &spec, 800.0, 600.0)
        else {
            panic!("liquid glass must be one runtime shader");
        };
        assert_eq!(shader.uniforms()[GLASS_REFRACTION_CURVE_UNIFORM], expected);
    }
}

#[test]
fn loupe_and_menu_use_the_same_wcksrd_program() {
    let loupe_spec = LiquidLoupeSpec::default();
    let RenderEffect::Shader { shader: loupe } = liquid_loupe_effect((117.0, 82.0), &loupe_spec)
    else {
        panic!("loupe must use the shared runtime shader");
    };
    assert_eq!(loupe.uniforms()[9], 0.34);
    assert_eq!(loupe.uniforms()[GLASS_REFRACTION_CURVE_UNIFORM], 0.25);
    assert_eq!(
        loupe.uniforms()[GLASS_DISPERSION_UNIFORM],
        loupe_spec.dispersion
    );
    assert_eq!(loupe.uniforms()[80], 1.0);
    assert!(loupe.input_padding() >= 75.0);

    let RenderEffect::Chain { first, second } = liquid_menu_glass_effect((240.0, 44.0), 8.0, 1.0)
    else {
        panic!("a heavy settled blur must chain a Gaussian into the shader");
    };
    let RenderEffect::Blur { radius_x, .. } = *first else {
        panic!("the chain's first stage is the Gaussian remainder");
    };
    assert!(radius_x > 0.0);
    let RenderEffect::Shader { shader: menu } = second.as_ref() else {
        panic!("the chain's second stage is the wcKSRD program");
    };
    assert_eq!(menu.uniforms()[9], 0.10);
    assert_eq!(menu.uniforms()[GLASS_REFRACTION_CURVE_UNIFORM], 0.25);
    assert!(menu.uniforms()[GLASS_BLUR_RADIUS_UNIFORM] <= 2.0 + 1.0e-6);
}

#[test]
fn liquid_glass_effect_multi_handles_empty_and_multiple_rects() {
    let spec = LiquidGlassSpec::default();
    assert!(liquid_glass_effect_multi(&[], &spec, 800.0, 600.0).is_none());
    let rects = [rect(), rect()];
    assert!(matches!(
        liquid_glass_effect_multi(&rects, &spec, 800.0, 600.0),
        Some(RenderEffect::Chain { .. })
    ));
}

#[test]
fn glass_material_folds_default_matches_native_targets() {
    assert_eq!(
        glass_material_folds_enabled(),
        cfg!(not(target_arch = "wasm32")),
        "material folding default should enable native builds",
    );
}

#[test]
fn folded_glass_pins_key_fill_and_face_tone_modes() {
    let override_val = |shader: &RuntimeShader, name: &str| {
        shader
            .overrides()
            .iter()
            .find_map(|(flag, value)| (*flag == name).then_some(*value))
    };
    let mut inactive = RuntimeShader::new(LIQUID_GLASS_WGSL);
    specialize_liquid_glass_with_folds(&mut inactive, true);
    assert_eq!(
        override_val(&inactive, "GLASS_KEY_FILL_MODE"),
        Some(0.0),
        "inactive key fill should pin GLASS_KEY_FILL_MODE to 0",
    );
    assert_eq!(
        override_val(&inactive, "GLASS_FACE_TONE_MODE"),
        Some(0.0),
        "inactive face tone should pin GLASS_FACE_TONE_MODE to 0",
    );

    let mut active = RuntimeShader::new(LIQUID_GLASS_WGSL);
    active.set_float(GLASS_KEY_FILL_UNIFORM, 0.5);
    active.set_float(GLASS_FACE_TONE_UNIFORM + 4, 1.0);
    specialize_liquid_glass_with_folds(&mut active, true);
    assert_eq!(
        override_val(&active, "GLASS_KEY_FILL_MODE"),
        Some(1.0),
        "active key fill should pin GLASS_KEY_FILL_MODE to 1",
    );
    assert_eq!(
        override_val(&active, "GLASS_FACE_TONE_MODE"),
        Some(1.0),
        "active face tone should pin GLASS_FACE_TONE_MODE to 1",
    );

    let mut unfolded = active.clone();
    specialize_liquid_glass_with_folds(&mut unfolded, false);
    assert_eq!(
        override_val(&unfolded, "GLASS_KEY_FILL_MODE"),
        None,
        "unfolded glass should leave GLASS_KEY_FILL_MODE unpinned",
    );
    assert_eq!(
        override_val(&unfolded, "GLASS_FACE_TONE_MODE"),
        None,
        "unfolded glass should leave GLASS_FACE_TONE_MODE unpinned",
    );
}
