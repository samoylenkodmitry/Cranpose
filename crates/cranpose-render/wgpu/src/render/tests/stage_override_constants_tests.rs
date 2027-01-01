use std::collections::BTreeSet;

use cranpose_ui_graphics::{
    BlendMode, FRAGMENT_KIND_ARC, FRAGMENT_KIND_FILL, FRAGMENT_KIND_LINE, FRAGMENT_KIND_STROKE,
    FRAGMENT_KIND_TRAPEZOID, framework_shaders as wgsl,
};
use naga::{Block, Expression, Function, Handle, Module, Override, Statement};

use super::{
    RunTier, SegmentClip, ShapeDepth, ShapePipelineKey, ShapeTurns, ShapeVariant, stage_constants,
};
use crate::{ablation::ShapeAblation, run_store::RunBufferMode};

fn collect_called_functions(block: &Block, out: &mut Vec<Handle<Function>>) {
    for statement in block {
        match statement {
            Statement::Block(inner) => collect_called_functions(inner, out),
            Statement::If { accept, reject, .. } => {
                collect_called_functions(accept, out);
                collect_called_functions(reject, out);
            }
            Statement::Switch { cases, .. } => {
                for case in cases {
                    collect_called_functions(&case.body, out);
                }
            }
            Statement::Loop {
                body, continuing, ..
            } => {
                collect_called_functions(body, out);
                collect_called_functions(continuing, out);
            }
            Statement::Call { function, .. } => out.push(*function),
            Statement::Emit(_)
            | Statement::Break
            | Statement::Continue
            | Statement::Return { .. }
            | Statement::Kill
            | Statement::ControlBarrier(_)
            | Statement::MemoryBarrier(_)
            | Statement::Store { .. }
            | Statement::ImageStore { .. }
            | Statement::ImageAtomic { .. }
            | Statement::Atomic { .. }
            | Statement::WorkGroupUniformLoad { .. }
            | Statement::RayQuery { .. }
            | Statement::SubgroupBallot { .. }
            | Statement::SubgroupGather { .. }
            | Statement::SubgroupCollectiveOperation { .. }
            | Statement::SubgroupBallotFindBit { .. }
            | Statement::CooperativeStore { .. }
            | Statement::RayPipelineFunction(_)
            | Statement::HitObject { .. }
            | Statement::DebugPrintf { .. } => {}
        }
    }
}

fn collect_global_overrides(
    module: &Module,
    expr: Handle<Expression>,
    visited_exprs: &mut BTreeSet<usize>,
    visited_overrides: &mut BTreeSet<Handle<Override>>,
) {
    if !visited_exprs.insert(expr.index()) {
        return;
    }
    match &module.global_expressions[expr] {
        Expression::Override(handle) => {
            if visited_overrides.insert(*handle)
                && let Some(init) = module.overrides[*handle].init
            {
                collect_global_overrides(module, init, visited_exprs, visited_overrides);
            }
        }
        Expression::Compose { components, .. } => {
            for &component in components {
                collect_global_overrides(module, component, visited_exprs, visited_overrides);
            }
        }
        Expression::Access { base, index } => {
            collect_global_overrides(module, *base, visited_exprs, visited_overrides);
            collect_global_overrides(module, *index, visited_exprs, visited_overrides);
        }
        Expression::AccessIndex { base, .. }
        | Expression::Splat { value: base, .. }
        | Expression::Swizzle { vector: base, .. }
        | Expression::Unary { expr: base, .. }
        | Expression::As { expr: base, .. }
        | Expression::Relational { argument: base, .. } => {
            collect_global_overrides(module, *base, visited_exprs, visited_overrides);
        }
        Expression::Binary { left, right, .. } => {
            collect_global_overrides(module, *left, visited_exprs, visited_overrides);
            collect_global_overrides(module, *right, visited_exprs, visited_overrides);
        }
        Expression::Select {
            condition,
            accept,
            reject,
        } => {
            collect_global_overrides(module, *condition, visited_exprs, visited_overrides);
            collect_global_overrides(module, *accept, visited_exprs, visited_overrides);
            collect_global_overrides(module, *reject, visited_exprs, visited_overrides);
        }
        Expression::Math {
            arg,
            arg1,
            arg2,
            arg3,
            ..
        } => {
            for handle in std::iter::once(*arg).chain(*arg1).chain(*arg2).chain(*arg3) {
                collect_global_overrides(module, handle, visited_exprs, visited_overrides);
            }
        }
        Expression::Literal(_) | Expression::Constant(_) | Expression::ZeroValue(_) => {}
        other => panic!("unexpected global expression in override initializer: {other:?}"),
    }
}

fn reachable_overrides(source: &str, entry_name: &str) -> BTreeSet<String> {
    let module = naga::front::wgsl::parse_str(source)
        .unwrap_or_else(|error| panic!("failed to parse WGSL for {entry_name}: {error}"));
    let entry = module
        .entry_points
        .iter()
        .find(|entry| entry.name == entry_name)
        .unwrap_or_else(|| panic!("missing entry point `{entry_name}`"));

    let mut stack = Vec::new();
    let mut visited_fns = BTreeSet::new();
    let mut visited_global_exprs = BTreeSet::new();
    let mut overrides = BTreeSet::new();

    let scan_fn = |function: &Function,
                   stack: &mut Vec<Handle<Function>>,
                   visited_global_exprs: &mut BTreeSet<usize>,
                   overrides: &mut BTreeSet<Handle<Override>>| {
        for (_, expr) in function.expressions.iter() {
            if let Expression::Override(handle) = *expr
                && overrides.insert(handle)
                && let Some(init) = module.overrides[handle].init
            {
                collect_global_overrides(&module, init, visited_global_exprs, overrides);
            }
        }
        collect_called_functions(&function.body, stack);
    };

    scan_fn(
        &entry.function,
        &mut stack,
        &mut visited_global_exprs,
        &mut overrides,
    );
    while let Some(handle) = stack.pop() {
        if visited_fns.insert(handle.index()) {
            scan_fn(
                &module.functions[handle],
                &mut stack,
                &mut visited_global_exprs,
                &mut overrides,
            );
        }
    }

    overrides
        .into_iter()
        .filter_map(|handle| module.overrides[handle].name.clone())
        .collect()
}

fn all_shape_entry_pairs() -> BTreeSet<(&'static str, &'static str)> {
    let kind_masks = [
        1u8 << FRAGMENT_KIND_FILL,
        1u8 << FRAGMENT_KIND_STROKE,
        1u8 << FRAGMENT_KIND_ARC,
        1u8 << FRAGMENT_KIND_LINE,
        1u8 << FRAGMENT_KIND_TRAPEZOID,
        (1u8 << FRAGMENT_KIND_FILL) | (1u8 << FRAGMENT_KIND_STROKE),
    ];
    let mut pairs = BTreeSet::new();
    for kinds in kind_masks {
        for solid in [false, true] {
            for clip in [
                SegmentClip::Untested,
                SegmentClip::Tested,
                SegmentClip::Rounded,
            ] {
                for dither in [false, true] {
                    for turns in [ShapeTurns::None, ShapeTurns::All, ShapeTurns::Mixed] {
                        for depth in [ShapeDepth::Off, ShapeDepth::Tested, ShapeDepth::Interior] {
                            let key = ShapePipelineKey {
                                blend_mode: BlendMode::SrcOver,
                                tier: RunTier::Store,
                                variant: ShapeVariant::from_parts(super::ShapeVariantParts {
                                    kinds,
                                    brush: None,
                                    solid,
                                    clip,
                                    interior: true,
                                    dither,
                                    ablation: ShapeAblation::default(),
                                }),
                                turns,
                                depth,
                            };
                            let program = key.program(RunBufferMode {
                                storage: false,
                                trig_fill: None,
                            });
                            pairs.insert((program.vertex_entry, program.fragment_entry));
                        }
                    }
                }
            }
        }
    }
    pairs
}

#[test]
fn shape_stage_constants_match_reachable_overrides_for_every_entry_point() {
    let sample_program = ShapePipelineKey {
        blend_mode: BlendMode::SrcOver,
        tier: RunTier::Store,
        variant: ShapeVariant::GENERAL,
        turns: ShapeTurns::None,
        depth: ShapeDepth::Off,
    }
    .program(RunBufferMode {
        storage: false,
        trig_fill: None,
    });
    let declared_program_keys: BTreeSet<String> = sample_program
        .constants
        .iter()
        .map(|(name, _)| (*name).to_string())
        .collect();
    let storage = wgsl::storage_shape_wgsl();
    let filling = wgsl::filling_shape_wgsl();
    let sources = [
        ("uniform", wgsl::SHAPE_WGSL),
        ("storage", storage.as_str()),
        ("filling", filling.as_str()),
    ];
    let mut mismatches = Vec::new();
    for (label, source) in sources {
        for (vertex_entry, fragment_entry) in all_shape_entry_pairs() {
            for entry in [vertex_entry, fragment_entry] {
                let expected: BTreeSet<String> = reachable_overrides(source, entry)
                    .intersection(&declared_program_keys)
                    .cloned()
                    .collect();
                let actual: BTreeSet<String> = stage_constants(entry, &sample_program.constants)
                    .into_iter()
                    .map(|(name, _)| name.to_string())
                    .collect();
                if actual != expected {
                    mismatches.push(format!(
                        "{label}:{entry} actual={actual:?} expected={expected:?}"
                    ));
                }
            }
        }
    }
    assert!(
        mismatches.is_empty(),
        "shape stage override mismatches:\n{}",
        mismatches.join("\n")
    );
    assert!(stage_constants("vs_record", &[]).is_empty());
}

#[test]
fn strip_and_projective_vertex_entries_reach_no_overrides_and_fragments_match() {
    let cases: &[(&str, &str, &str, &[&str])] = &[
        ("BLIT", wgsl::BLIT_WGSL, "blit_vs", &[]),
        ("BLIT", wgsl::BLIT_WGSL, "blit_fs", &[]),
        ("TEXEL_BLIT", wgsl::TEXEL_BLIT_WGSL, "texel_blit_vs", &[]),
        ("TEXEL_BLIT", wgsl::TEXEL_BLIT_WGSL, "texel_blit_fs", &[]),
        (
            "TEXEL_BLIT",
            wgsl::TEXEL_BLIT_WGSL,
            "rounded_texel_blit_vs",
            &[],
        ),
        (
            "TEXEL_BLIT",
            wgsl::TEXEL_BLIT_WGSL,
            "rounded_texel_blit_fs",
            &[],
        ),
        ("BLUR", wgsl::BLUR_WGSL, "fullscreen_vs", &[]),
        ("BLUR", wgsl::BLUR_WGSL, "blur_fs", &["BLUR_TILE_MODE"]),
        ("BLUR", wgsl::BLUR_WGSL, "blur_mean_fs", &[]),
        (
            "BLUR",
            wgsl::BLUR_WGSL,
            "blur_downsample_fs",
            &["BLUR_BLOCK", "BLUR_TILE_MODE"],
        ),
        (
            "PROJECTIVE_BLIT",
            wgsl::PROJECTIVE_BLIT_WGSL,
            "projective_blit_vs",
            &[],
        ),
        (
            "PROJECTIVE_BLIT",
            wgsl::PROJECTIVE_BLIT_WGSL,
            "projective_blit_fs",
            &["PROJECTIVE_TEXELS", "PROJECTIVE_ROUNDED"],
        ),
        ("OFFSET", wgsl::OFFSET_WGSL, "fullscreen_vs", &[]),
        ("OFFSET", wgsl::OFFSET_WGSL, "offset_fs", &[]),
    ];
    for &(label, source, entry, passed) in cases {
        let reachable = reachable_overrides(source, entry);
        if passed.is_empty() {
            assert!(
                reachable.is_empty(),
                "{label} entry `{entry}` unexpectedly reaches overrides: {reachable:?}"
            );
        } else {
            for &name in passed {
                assert!(
                    reachable.contains(name),
                    "{label} entry `{entry}` does not reach override `{name}` (reachable: {reachable:?})"
                );
            }
        }
    }
    for (name, source) in wgsl::RUNTIME_MODULES {
        let vertex_reachable = reachable_overrides(source, "fullscreen_vs");
        assert!(
            vertex_reachable.is_empty(),
            "runtime shader {name} vertex stage reaches overrides: {vertex_reachable:?}"
        );
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("failed to parse runtime shader {name}: {error}"));
        let declared: BTreeSet<String> = module
            .overrides
            .iter()
            .filter_map(|(_, item)| item.name.clone())
            .collect();
        let fragment_reachable = reachable_overrides(source, "effect_fs");
        let unused: BTreeSet<&String> = declared.difference(&fragment_reachable).collect();
        assert!(
            unused.is_empty(),
            "runtime shader {name} declares overrides unused by effect_fs: {unused:?}"
        );
    }
}

#[test]
fn builtin_wgsl_overrides_do_not_reference_other_overrides() {
    let storage = wgsl::storage_shape_wgsl();
    let filling = wgsl::filling_shape_wgsl();
    let modules = [
        ("SHADER", wgsl::SHAPE_WGSL),
        ("STORAGE_SHADER", storage.as_ref()),
        ("FILLING_SHADER", filling.as_ref()),
        ("BLIT", wgsl::BLIT_WGSL),
        ("BLUR", wgsl::BLUR_WGSL),
        ("PROJECTIVE_BLIT", wgsl::PROJECTIVE_BLIT_WGSL),
        ("OFFSET", wgsl::OFFSET_WGSL),
    ];
    for (label, source) in modules
        .into_iter()
        .chain(wgsl::RUNTIME_MODULES.iter().copied())
    {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|error| panic!("failed to parse {label}: {error}"));
        for (_, item) in module.overrides.iter() {
            let Some(init) = item.init else {
                continue;
            };
            let mut visited_exprs = BTreeSet::new();
            let mut referenced = BTreeSet::new();
            collect_global_overrides(&module, init, &mut visited_exprs, &mut referenced);
            assert!(
                referenced.is_empty(),
                "{label} override `{:?}` derives from other override(s); Safari 26.5 WebGPU rejects derived overrides",
                item.name
            );
        }
    }
}
