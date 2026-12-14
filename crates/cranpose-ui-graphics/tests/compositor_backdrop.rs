use cranpose_ui_graphics::{
    BackdropCapability, BackdropClientId, BackdropContractError, BackdropScratchClass,
    BackdropScratchLedger, BackdropShaderPass, COMPOSITOR_BACKDROP_CONTRACT_VERSION, Color,
    CompositorBackdropLimits, CompositorSurfaceId, CompositorSurfaceInput, CornerRadii,
    DEFAULT_MAX_BACKDROP_UNIFORM_BYTES, Point, ProtectedBackdropPolicy,
    RUNTIME_SHADER_PRELUDE_WGSL, Rect, RenderEffect, RuntimeShader, ScopedBackdropRegion,
    SurfaceScanoutMode, TrustedBackdropShaderId, WindowBackdropMetadata, plan_compositor_backdrops,
};

const DISPLAY: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 1920.0,
    height: 1080.0,
};

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn pass(shader_id: u64, margin_px: u16, uniform_len: usize) -> BackdropShaderPass {
    let bytes = vec![0x2A_u8; uniform_len];
    BackdropShaderPass::new(TrustedBackdropShaderId(shader_id), margin_px, &bytes)
        .expect("test pass fits uniform limit")
}

fn surface<'a>(
    id: u64,
    bounds: Rect,
    capability: BackdropCapability,
    backdrop: &'a WindowBackdropMetadata,
    damage: &'a [Rect],
) -> CompositorSurfaceInput<'a> {
    CompositorSurfaceInput {
        surface_id: CompositorSurfaceId(id),
        client_id: BackdropClientId(id),
        bounds,
        protected: false,
        capability,
        backdrop,
        damage,
    }
}

#[test]
fn unused_and_denied_surfaces_bypass_direct_scanout_at_zero_cost() {
    let empty = WindowBackdropMetadata::empty();
    assert!(
        empty.direct_scanout_eligible(),
        "empty backdrop metadata must remain direct-scanout eligible"
    );
    let validated = empty
        .validate(BackdropCapability::Denied)
        .expect("empty metadata validates even when backdrop capability is denied");
    assert!(
        validated.direct_scanout_bypass,
        "empty metadata must take the zero-cost direct-scanout bypass"
    );

    let mut scratch = BackdropScratchLedger::new();
    let surfaces = [
        CompositorSurfaceInput {
            surface_id: CompositorSurfaceId(1),
            client_id: BackdropClientId(10),
            bounds: DISPLAY,
            protected: false,
            capability: BackdropCapability::Denied,
            backdrop: &empty,
            damage: &[rect(0.0, 0.0, 200.0, 200.0)],
        },
        CompositorSurfaceInput {
            surface_id: CompositorSurfaceId(2),
            client_id: BackdropClientId(20),
            bounds: rect(100.0, 100.0, 600.0, 400.0),
            protected: false,
            capability: BackdropCapability::Granted(CompositorBackdropLimits::default()),
            backdrop: &empty,
            damage: &[],
        },
    ];
    let plan =
        plan_compositor_backdrops(DISPLAY, &surfaces, &mut scratch).expect("bypass plan succeeds");
    assert!(
        plan.is_bypass(),
        "plan with no active backdrop regions must take zero-cost bypass"
    );
    assert_eq!(
        plan.total_scratch_bytes, 0,
        "bypass plan must reserve zero scratch bytes"
    );
    assert_eq!(
        scratch.total_reserved_bytes(),
        0,
        "scratch ledger must hold zero bytes on bypass"
    );
    assert_eq!(
        plan.surface_modes,
        vec![
            (
                CompositorSurfaceId(1),
                SurfaceScanoutMode::DirectScanoutBypass
            ),
            (
                CompositorSurfaceId(2),
                SurfaceScanoutMode::DirectScanoutBypass
            ),
        ],
        "both surfaces must stay in DirectScanoutBypass"
    );
}

#[test]
fn metadata_validation_rejects_bad_version_denied_capability_and_over_cap_requests() {
    let limits = CompositorBackdropLimits::default();
    let region = ScopedBackdropRegion::new(
        rect(0.0, 0.0, 200.0, 120.0),
        CornerRadii::uniform(12.0),
        0.9,
        [pass(1, 16, 64)],
    )
    .expect("valid region");
    let meta = WindowBackdropMetadata::new(vec![region]);

    let mut bad_version = meta.clone();
    bad_version.version = COMPOSITOR_BACKDROP_CONTRACT_VERSION + 1;
    assert!(
        matches!(
            bad_version.validate(BackdropCapability::Granted(limits)),
            Err(BackdropContractError::UnsupportedVersion { .. })
        ),
        "unknown contract version must be rejected"
    );

    assert_eq!(
        meta.validate(BackdropCapability::Denied),
        Err(BackdropContractError::CapabilityDenied),
        "non-empty backdrop metadata must fail when client capability is denied"
    );

    assert!(
        matches!(
            BackdropShaderPass::new(
                TrustedBackdropShaderId(1),
                8,
                &[0_u8; DEFAULT_MAX_BACKDROP_UNIFORM_BYTES + 1],
            ),
            Err(BackdropContractError::UniformBlockTooLarge { .. })
        ),
        "uniform block over 256 B must be rejected"
    );

    assert!(
        matches!(
            ScopedBackdropRegion::new(
                rect(0.0, 0.0, 100.0, 100.0),
                CornerRadii::uniform(0.0),
                1.0,
                [
                    pass(1, 4, 16),
                    pass(2, 4, 16),
                    pass(3, 4, 16),
                    pass(4, 4, 16),
                    pass(5, 4, 16),
                ],
            ),
            Err(BackdropContractError::TooManyPasses { .. })
        ),
        "more than 4 passes in one region must be rejected"
    );

    let over_margin = WindowBackdropMetadata::new(vec![
        ScopedBackdropRegion::new(
            rect(0.0, 0.0, 100.0, 100.0),
            CornerRadii::uniform(0.0),
            1.0,
            [pass(1, 40, 16), pass(2, 25, 16)],
        )
        .expect("two passes fit array cap"),
    ]);
    assert_eq!(
        over_margin.validate(BackdropCapability::Granted(limits)),
        Err(BackdropContractError::SamplingMarginExceeded {
            region_index: 0,
            margin_px: 65,
            max_px: 64,
        }),
        "cumulative sampling margin 65 px > 64 px must be rejected"
    );

    let tight_footprint = CompositorBackdropLimits {
        max_cumulative_footprint_pixels: 10_000,
        ..limits
    };
    assert!(
        matches!(
            meta.validate(BackdropCapability::Granted(tight_footprint)),
            Err(BackdropContractError::CumulativeFootprintExceeded { .. })
        ),
        "expanded capture footprint exceeding cap must be rejected"
    );

    let bad_alpha = WindowBackdropMetadata::new(vec![
        ScopedBackdropRegion::new(
            rect(0.0, 0.0, 80.0, 80.0),
            CornerRadii::uniform(0.0),
            1.5,
            [pass(1, 4, 16)],
        )
        .expect("constructed for validation"),
    ]);
    assert!(
        matches!(
            bad_alpha.validate(BackdropCapability::Granted(limits)),
            Err(BackdropContractError::InvalidAlpha { .. })
        ),
        "out-of-range alpha must be rejected"
    );
}

#[test]
fn stacked_backdrops_propagate_damage_upward_and_exclude_protected_surfaces() {
    let limits = CompositorBackdropLimits::default();
    let empty = WindowBackdropMetadata::empty();

    // Middle translucent window reads a 24 px margin around (100, 100, 200, 160).
    // Its expanded capture rect reaches x=[76..324], y=[76..284].
    let mid_meta = WindowBackdropMetadata::new(vec![
        ScopedBackdropRegion::new(
            rect(0.0, 0.0, 200.0, 160.0),
            CornerRadii::uniform(16.0),
            0.95,
            [pass(10, 12, 32), pass(11, 12, 32)],
        )
        .expect("mid backdrop region"),
    ]);

    // Top translucent window overlaps the right edge of the middle window and
    // sits 10 px away from a protected video surface at x=[420..620]. Its 20 px
    // sampling margin reaches into the protected surface and must record an
    // exclusion rect covering that overlap.
    let top_meta = WindowBackdropMetadata::new(vec![
        ScopedBackdropRegion::new(
            rect(0.0, 0.0, 160.0, 140.0),
            CornerRadii::uniform(12.0),
            0.9,
            [pass(20, 20, 48)],
        )
        .expect("top backdrop region"),
    ]);

    // Wallpaper damages a small strip at x=[80..90], y=[120..140]: outside the
    // middle window's raw bounds (x>=100), but inside its 24 px margin (x>=76).
    let wallpaper_damage = [rect(80.0, 120.0, 10.0, 20.0)];
    let surfaces = [
        surface(
            1,
            DISPLAY,
            BackdropCapability::Denied,
            &empty,
            &wallpaper_damage,
        ),
        CompositorSurfaceInput {
            protected: true,
            ..surface(
                2,
                rect(420.0, 100.0, 200.0, 160.0),
                BackdropCapability::Denied,
                &empty,
                &[],
            )
        },
        surface(
            3,
            rect(100.0, 100.0, 200.0, 160.0),
            BackdropCapability::Granted(limits),
            &mid_meta,
            &[],
        ),
        surface(
            4,
            rect(250.0, 110.0, 160.0, 140.0),
            BackdropCapability::Granted(limits),
            &top_meta,
            &[],
        ),
    ];

    let mut scratch = BackdropScratchLedger::new();
    let plan = plan_compositor_backdrops(DISPLAY, &surfaces, &mut scratch)
        .expect("stacked backdrop plan succeeds");
    assert_eq!(
        plan.steps.len(),
        2,
        "plan must schedule middle then top backdrop step in bottom-to-top order"
    );
    assert_eq!(
        plan.steps[0].surface_id,
        CompositorSurfaceId(3),
        "middle surface must execute before top surface"
    );
    assert_eq!(
        plan.steps[1].surface_id,
        CompositorSurfaceId(4),
        "top surface must execute after middle surface"
    );
    assert!(
        plan.steps[0].dirty,
        "wallpaper damage inside the 24 px sampling margin must dirty the middle backdrop"
    );
    assert!(
        plan.steps[1].dirty,
        "middle backdrop region damage must propagate upward to dirty the overlapping top backdrop"
    );
    assert!(
        plan.steps[0].protected_exclusions.is_empty(),
        "middle capture (x<=324) does not reach the protected surface (x>=420)"
    );
    assert_eq!(
        plan.steps[1].protected_exclusions,
        vec![rect(420.0, 100.0, 10.0, 160.0)],
        "top capture (x=[230..430], y=[90..270]) must record the exact 10x160 protected overlap"
    );
    assert_eq!(
        ProtectedBackdropPolicy::default(),
        ProtectedBackdropPolicy::SubstituteColor(Color::BLACK),
        "default protected substitution policy must mask protected pixels with solid color"
    );
}

#[test]
fn scratch_ledger_enforces_size_classed_caps_and_reclaims_on_client_death() {
    let client_a = BackdropClientId(101);
    let client_b = BackdropClientId(202);
    let meta = WindowBackdropMetadata::new(vec![
        ScopedBackdropRegion::new(
            rect(0.0, 0.0, 150.0, 90.0),
            CornerRadii::uniform(0.0),
            1.0,
            [pass(7, 10, 16)],
        )
        .expect("region"),
    ]);
    // Expanded capture is 170x110 -> size-classed to 192x128 (quantum 64) -> 98,304 B.
    let expected_class = BackdropScratchClass::for_rect(rect(0.0, 0.0, 170.0, 110.0), 64);
    assert_eq!(
        expected_class,
        BackdropScratchClass {
            width: 192,
            height: 128,
        },
        "170x110 capture must round up to 192x128 size class at 64 px quantum"
    );
    assert_eq!(
        expected_class.bytes(),
        192 * 128 * 4,
        "192x128 RGBA8 scratch must equal 98,304 bytes"
    );

    let limits_a = CompositorBackdropLimits {
        max_scratch_bytes: expected_class.bytes(),
        ..CompositorBackdropLimits::default()
    };
    let limits_b_too_tight = CompositorBackdropLimits {
        max_scratch_bytes: expected_class.bytes() - 1,
        ..CompositorBackdropLimits::default()
    };

    let mut scratch = BackdropScratchLedger::new();
    let surface_a = [CompositorSurfaceInput {
        surface_id: CompositorSurfaceId(10),
        client_id: client_a,
        bounds: rect(50.0, 50.0, 150.0, 90.0),
        protected: false,
        capability: BackdropCapability::Granted(limits_a),
        backdrop: &meta,
        damage: &[],
    }];
    let plan_a = plan_compositor_backdrops(DISPLAY, &surface_a, &mut scratch)
        .expect("client A fits its scratch cap");
    assert_eq!(
        plan_a.total_scratch_bytes,
        expected_class.bytes(),
        "plan total scratch must equal client A's size-classed reservation"
    );
    assert_eq!(
        scratch.reserved_bytes(client_a),
        expected_class.bytes(),
        "ledger must track client A's exact bytes"
    );

    // Client B exceeds its cap: planning rejects without mutating client A's ledger.
    let surface_b = [CompositorSurfaceInput {
        surface_id: CompositorSurfaceId(20),
        client_id: client_b,
        bounds: rect(300.0, 50.0, 150.0, 90.0),
        protected: false,
        capability: BackdropCapability::Granted(limits_b_too_tight),
        backdrop: &meta,
        damage: &[],
    }];
    assert_eq!(
        plan_compositor_backdrops(DISPLAY, &surface_b, &mut scratch),
        Err(BackdropContractError::ScratchBudgetExceeded {
            bytes: expected_class.bytes(),
            max_bytes: expected_class.bytes() - 1,
        }),
        "over-budget client B must be rejected cleanly"
    );
    assert_eq!(
        scratch.reserved_bytes(client_b),
        0,
        "rejected client B must leak zero scratch bytes"
    );
    assert_eq!(
        scratch.reserved_bytes(client_a),
        expected_class.bytes(),
        "client A's reservation must stay intact after client B is rejected"
    );

    // Client A crashes/exits: reclaim frees 100% of its scratch bytes.
    let freed = scratch.reclaim_client(client_a);
    assert_eq!(
        freed,
        expected_class.bytes(),
        "reclaim_client must return exact bytes freed for dead client A"
    );
    assert_eq!(
        scratch.total_reserved_bytes(),
        0,
        "ledger must reach zero bytes after client A reclaim"
    );
}

#[test]
fn render_effect_shader_chain_lowers_into_scoped_backdrop_region() {
    let mut s1 = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return textureSampleLevel(input_texture, input_sampler, input.uv, 0.0) * u[0u].x;
         }}"
    ));
    s1.set_float(0, 0.75);
    s1.set_input_padding(8.0);
    let h1 = s1.source_hash();

    let mut s2 = RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return textureSampleLevel(input_texture, input_sampler, input.uv, 0.0) + vec4<f32>(u[0u].y);
         }}"
    ));
    s2.set_float4(0, 0.0, 0.25, 0.0, 0.0);
    s2.set_input_padding(4.0);
    let h2 = s2.source_hash();

    let chain = RenderEffect::runtime_shader(s1).then(RenderEffect::runtime_shader(s2));
    let region = ScopedBackdropRegion::from_render_effect(
        rect(10.0, 20.0, 120.0, 80.0),
        CornerRadii::uniform(10.0),
        0.9,
        &chain,
        2.0,
        |shader| Some(TrustedBackdropShaderId(shader.source_hash())),
    )
    .expect("two-pass shader chain lowers into scoped backdrop region");

    assert_eq!(region.passes.len(), 2, "chain must lower into 2 passes");
    assert_eq!(
        region.passes[0].shader(),
        TrustedBackdropShaderId(h1),
        "first pass must carry first shader's trusted handle"
    );
    assert_eq!(
        region.passes[1].shader(),
        TrustedBackdropShaderId(h2),
        "second pass must carry second shader's trusted handle"
    );
    assert_eq!(
        region.cumulative_sampling_margin_px(),
        24,
        "at 2x scale, 8 px + 4 px padding must yield 24 px cumulative margin"
    );
    assert_eq!(
        region.expanded_capture_rect(Point::new(100.0, 200.0)),
        rect(86.0, 196.0, 168.0, 128.0),
        "expanded capture rect must shift by surface origin and expand by 24 px per side"
    );

    let blur_err = ScopedBackdropRegion::from_render_effect(
        rect(0.0, 0.0, 40.0, 40.0),
        CornerRadii::uniform(0.0),
        1.0,
        &RenderEffect::blur(8.0),
        1.0,
        |shader| Some(TrustedBackdropShaderId(shader.source_hash())),
    );
    assert_eq!(
        blur_err,
        Err(BackdropContractError::UnsupportedEffectPass),
        "non-shader RenderEffect::Blur must be rejected until lowered to a trusted shader pass"
    );
}
