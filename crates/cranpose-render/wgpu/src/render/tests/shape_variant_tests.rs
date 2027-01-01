use cranpose_core::collections::map::HashSet;
use cranpose_ui_graphics::{
    BRUSH_KIND_LINEAR, BlendMode, FRAGMENT_KIND_FILL, RecordLane, RecordSegment,
};

use super::{
    RunTier, SegmentClip, ShapeDepth, ShapePipelineKey, ShapeProgram, ShapeTurns, ShapeVariant,
    ViewportSnap,
};
use crate::{ablation::ShapeAblation, render::PassDepth};

fn fill_segment(gradient: bool, vertex_gradient: bool, interiors: bool) -> RecordSegment {
    RecordSegment {
        lane: RecordLane::Shapes,
        start: 0,
        count: 1,
        blend: BlendMode::SrcOver,
        gradient,
        vertex_gradient,
        brushes: if gradient || vertex_gradient {
            1 << BRUSH_KIND_LINEAR
        } else {
            1
        },
        kinds: 1 << FRAGMENT_KIND_FILL,
        band_class: 0,
        interiors,
        occluders: false,
        bare_interiors: interiors,
    }
}

fn variant(segment: RecordSegment, clipped: bool) -> ShapeVariant {
    let clip = if clipped {
        SegmentClip::Tested
    } else {
        SegmentClip::Untested
    };
    ShapeVariant::of_segment(
        &segment,
        clip,
        ShapeAblation::default(),
        false,
        (true, true),
    )
}

fn key(segment: RecordSegment) -> ShapePipelineKey {
    ShapePipelineKey {
        blend_mode: BlendMode::SrcOver,
        tier: RunTier::Arena,
        variant: variant(segment, false),
        turns: ShapeTurns::None,
        depth: ShapeDepth::Off,
    }
}

#[test]
fn vertex_gradients_draw_on_the_solid_fill_entries_with_the_dither() {
    let dithered = variant(fill_segment(false, true, false), false);
    assert_eq!(
        dithered.entries(true),
        ("vs_record_dithered_fill", "fs_dithered_fill")
    );
    assert_eq!(
        dithered.entries(false),
        ("vs_record_solid", "fs_solid"),
        "turned records read their position and dither from the solid vectors"
    );
    assert_eq!(
        variant(fill_segment(false, true, false), true).entries(true),
        ("vs_record_solid", "fs_solid"),
        "a clipped batch dithers on the solid vectors too"
    );
    assert_eq!(
        variant(fill_segment(false, false, false), false).entries(true),
        ("vs_record_plain_fill", "fs_plain_fill"),
        "a batch without them keeps the plain fill"
    );
    assert_eq!(
        variant(fill_segment(true, false, false), false).entries(true),
        ("vs_record_gradient_fill", "fs_gradient_fill"),
        "a gradient sampled per fragment keeps its own batch"
    );
}

#[test]
fn a_joined_key_adds_the_dither_to_a_solid_batch_and_the_interior_test_to_a_gradient_one() {
    let solid = key(fill_segment(false, false, false));
    let dithered = key(fill_segment(false, true, false));
    assert_ne!(solid, dithered);
    assert_eq!(solid.joined(), dithered);
    assert_eq!(dithered.joined(), dithered);
    let untested = key(fill_segment(true, false, false));
    let tested = key(fill_segment(true, false, true));
    assert_ne!(untested, tested);
    assert_eq!(untested.joined(), tested);
    assert_eq!(tested.joined(), tested);
}

#[test]
fn vertex_shading_requires_an_aligned_placement_and_viewport_without_turns() {
    use cranpose_ui_graphics::Point;

    use crate::{
        geometry::SegmentTransform,
        render::ViewportUniformParams,
        scene::{Placement, SnapAnchor},
    };

    let segment = fill_segment(false, true, false);
    for snapped in [false, true] {
        for offset in [[0.0, 0.0], [3.0, -2.0], [0.13, 0.0]] {
            for turns in [ShapeTurns::None, ShapeTurns::All, ShapeTurns::Mixed] {
                let placement = Placement::at(
                    Point::default(),
                    snapped.then(|| SnapAnchor::rigid(Point::default())),
                    None,
                );
                let viewport = ViewportUniformParams {
                    width: 256,
                    height: 256,
                    offset,
                    transform: SegmentTransform::Identity,
                    origin: [0.0; 2],
                    depth_base: 0.0,
                    viewport: None,
                };
                let key = ShapePipelineKey::of_run(
                    &segment,
                    &placement,
                    RunTier::Arena,
                    ShapeAblation::default(),
                    turns,
                    (PassDepth::Off, SegmentClip::Untested),
                    ViewportSnap::of(viewport.offset),
                );
                let vertex = snapped && offset[0].fract() == 0.0 && turns == ShapeTurns::None;
                assert_eq!(
                    key.variant.solid(),
                    vertex,
                    "{snapped} {offset:?} {turns:?}"
                );
                assert_eq!(key.variant.dither(), vertex);
                if !vertex {
                    assert_eq!(
                        key.variant.entries(true),
                        ("vs_record_gradient_fill", "fs_gradient_fill")
                    );
                }
            }
        }
    }
}

#[test]
fn a_solid_fill_draws_with_the_pipeline_of_a_run_that_holds_it() {
    use cranpose_ui_graphics::{Color, CornerRadii, Point, Rect, ShapeRecorder};

    use crate::scene::{Placement, SnapAnchor};

    let fills = [
        (8.0, None, 1.0),
        (90.0, Some(12.0), 1.0),
        (90.0, Some(12.0), 0.5),
    ];
    let clips = [
        SegmentClip::Untested,
        SegmentClip::Tested,
        SegmentClip::Rounded,
    ];
    for (side, radius, alpha) in fills {
        let (_, _, segment) = ShapeRecorder::solid_background_record(
            Rect::from_size(cranpose_ui_graphics::Size::new(side, side)),
            radius.map(CornerRadii::uniform),
            Color(0.2, 0.4, 0.6, alpha),
        );
        for anchor in [None, Some(SnapAnchor::rigid(Point::default()))] {
            let placement = Placement::at(Point::new(3.0, 4.0), anchor, None);
            for clip in clips {
                for turns in [ShapeTurns::None, ShapeTurns::All, ShapeTurns::Mixed] {
                    for depth in [PassDepth::Off, PassDepth::On] {
                        for (material, fill) in [(false, false), (true, false), (false, true)] {
                            let ablation = ShapeAblation { material, fill };
                            assert_eq!(
                                ShapePipelineKey::of_solid_fill(ablation, turns, (depth, clip)),
                                ShapePipelineKey::of_run(
                                    &segment,
                                    &placement,
                                    RunTier::Arena,
                                    ablation,
                                    turns,
                                    (depth, clip),
                                    ViewportSnap::Whole,
                                )
                            );
                        }
                    }
                }
            }
        }
    }
}

/// The GL backend lowers each program with its constants applied and the
/// branches they decide removed. Every program a segment can select must
/// still lower to WebGL's GLSL ES 300 that way.
#[test]
fn a_depth_pass_draws_with_the_programs_a_pass_without_one_compiled() {
    use cranpose_ui_graphics::{FRAGMENT_KIND_LINE, FRAGMENT_KIND_STROKE, FRAGMENT_KIND_TRAPEZOID};

    // A driver compiles a program once: pipelines that differ only in their
    // depth state then cost no compile of their own.
    let mode = crate::run_store::RunBufferMode {
        storage: true,
        trig_fill: None,
    };
    let program = |key: ShapePipelineKey| {
        let program = key.program(mode);
        (
            program.vertex_entry,
            program.fragment_entry,
            program.constants,
        )
    };
    let fill = 1 << FRAGMENT_KIND_FILL;
    let segments = [
        fill_segment(false, false, true),
        fill_segment(true, false, true),
        RecordSegment {
            kinds: fill | (1 << FRAGMENT_KIND_STROKE),
            ..fill_segment(false, false, true)
        },
        RecordSegment {
            kinds: fill | (1 << FRAGMENT_KIND_LINE) | (1 << FRAGMENT_KIND_TRAPEZOID),
            ..fill_segment(false, false, true)
        },
    ];
    let mut interiors = Vec::new();
    for segment in segments {
        let plain = key(segment);
        let tested = ShapePipelineKey {
            depth: ShapeDepth::Tested,
            ..plain
        };
        assert_eq!(program(tested), program(plain), "{plain:?}");
        let interior = tested
            .interior()
            .unwrap_or_else(|| panic!("{tested:?} lays interiors down"));
        interiors.push((interior, program(interior)));
    }
    assert!(
        interiors.windows(2).all(|pair| pair[0] == pair[1]),
        "every variant on one tier and turns lays its interiors down with one pipeline: \
         {interiors:?}"
    );
}

// The templates of a page hold these constants' values for every program of
// the arena.
fn assert_decided(program: &ShapeProgram) {
    for (decided, value) in cranpose_ui_graphics::framework_shaders::WEBGL_CONSTANTS {
        let value = match value {
            "false" => 0.0,
            "TIER_ARENA" => f64::from(RunTier::Arena as u8),
            other => panic!("{decided}: {other}"),
        };
        assert!(
            program.constants.contains(&(decided, value)),
            "{decided} is {value} on WebGL: {:?}",
            program.constants
        );
    }
}

#[test]
fn every_shape_program_lowers_to_webgl_with_its_decided_branches_removed() {
    use cranpose_ui_graphics::{
        FRAGMENT_KIND_ARC, FRAGMENT_KIND_LINE, FRAGMENT_KIND_STROKE, FRAGMENT_KIND_TRAPEZOID,
    };

    let shader = crate::gles_lowering::ParsedShader::new(
        cranpose_ui_graphics::framework_shaders::SHAPE_WGSL,
    )
    .unwrap_or_else(|error| panic!("shape.wgsl: {error}"));
    let webgl = crate::run_store::RunBufferMode {
        storage: false,
        trig_fill: None,
    };
    let fill = 1 << FRAGMENT_KIND_FILL;
    let kind_sets = [
        fill,
        1 << FRAGMENT_KIND_STROKE,
        1 << FRAGMENT_KIND_ARC,
        1 << FRAGMENT_KIND_LINE,
        1 << FRAGMENT_KIND_TRAPEZOID,
        fill | (1 << FRAGMENT_KIND_STROKE) | (1 << FRAGMENT_KIND_ARC),
        fill | (1 << FRAGMENT_KIND_LINE) | (1 << FRAGMENT_KIND_TRAPEZOID),
    ];
    let mut keys = Vec::new();
    for kinds in kind_sets {
        for (gradient, vertex_gradient) in [(false, false), (false, true), (true, false)] {
            for clip in [
                SegmentClip::Untested,
                SegmentClip::Tested,
                SegmentClip::Rounded,
            ] {
                for turns in [ShapeTurns::None, ShapeTurns::All, ShapeTurns::Mixed] {
                    let segment = RecordSegment {
                        kinds,
                        ..fill_segment(gradient, vertex_gradient, true)
                    };
                    let variant = ShapeVariant::of_segment(
                        &segment,
                        clip,
                        ShapeAblation::default(),
                        false,
                        (turns == ShapeTurns::None, true),
                    );
                    keys.push(ShapePipelineKey {
                        variant,
                        turns,
                        ..key(segment)
                    });
                }
            }
        }
    }
    for tier in [RunTier::Store, RunTier::Arena, RunTier::Either] {
        for depth in [ShapeDepth::Off, ShapeDepth::Tested, ShapeDepth::Interior] {
            keys.push(ShapePipelineKey {
                tier,
                depth,
                ..key(fill_segment(false, false, true))
            });
        }
    }
    let mut lowered = HashSet::default();
    for key in keys {
        let program = key.program(webgl);
        if key.tier == RunTier::Arena {
            assert_decided(&program);
        }
        let constants = naga::back::PipelineConstants::from_iter(
            program
                .constants
                .iter()
                .map(|&(name, value)| (name.to_string(), value)),
        );
        for (entry, stage) in [
            (program.vertex_entry, naga::ShaderStage::Vertex),
            (program.fragment_entry, naga::ShaderStage::Fragment),
        ] {
            let bits = program.constants.map(|(_, value)| value.to_bits());
            if lowered.insert((entry, bits)) {
                shader
                    .lower_to_gles(entry, stage, &constants)
                    .unwrap_or_else(|error| panic!("{entry} for {key:?}: {error}"));
            }
        }
    }
}

#[test]
fn undithered_rounded_path_slices_widen_only_on_wasm() {
    use cranpose_ui_graphics::FRAGMENT_KIND_TRAPEZOID;

    let path_segment = |vertex_gradient: bool| RecordSegment {
        kinds: 1 << FRAGMENT_KIND_TRAPEZOID,
        ..fill_segment(false, vertex_gradient, false)
    };
    let slice_key =
        |clip: SegmentClip, vertex_gradient: bool, turns: ShapeTurns| ShapePipelineKey {
            blend_mode: BlendMode::SrcOver,
            tier: RunTier::Arena,
            variant: ShapeVariant::of_segment(
                &path_segment(vertex_gradient),
                clip,
                ShapeAblation::default(),
                false,
                (turns == ShapeTurns::None, true),
            ),
            turns,
            depth: ShapeDepth::Off,
        };

    let undithered_rounded = slice_key(SegmentClip::Rounded, false, ShapeTurns::None);
    let dithered_rounded = slice_key(SegmentClip::Rounded, true, ShapeTurns::None);
    assert_ne!(undithered_rounded, dithered_rounded);
    let expected = if cfg!(target_arch = "wasm32") {
        dithered_rounded
    } else {
        undithered_rounded
    };
    assert_eq!(undithered_rounded.drawn_with(), expected);
    assert_eq!(dithered_rounded.drawn_with(), dithered_rounded);

    // Non-rounded clips and turned slices keep their own undithered pipelines everywhere.
    for other in [
        slice_key(SegmentClip::Untested, false, ShapeTurns::None),
        slice_key(SegmentClip::Tested, false, ShapeTurns::None),
        slice_key(SegmentClip::Rounded, false, ShapeTurns::All),
    ] {
        assert_eq!(other.drawn_with(), other, "{other:?}");
    }
}
