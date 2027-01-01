// End-to-end behavioral verification of compact SolidFill background storage,
// compact 8-byte ParentLeaves spans, sparse redrawn-reach marks, and compact
// TextPrimitiveNode rect/clip updates through public scene APIs.

use std::{cell::Cell, rc::Rc};

use cranpose_core::MutableState;
use cranpose_render_common::{
    RenderScene,
    scene_store::{ItemRef, LayerRef, RecordEvents},
};
use cranpose_ui::{
    Box, BoxSpec, Color, Column, ColumnSpec, Modifier, RoundedCornerShape, Size, Text,
    TextLayoutOptions, TextOverflow, TextStyle, TextWithOptions, run_test_composition,
};
use cranpose_ui_graphics::{CornerRadii, DrawPrimitive, Rect};

use crate::scene_probe::{fresh_graph, initial_graph, solid_rects, update_scene};

// Hands a state out of the composition to the test.
type StateSlot<T> = Rc<Cell<Option<MutableState<T>>>>;

const VIEWPORT: Size = Size::new(400.0, 400.0);

fn first_shape_primitives(layer: LayerRef<'_>) -> (bool, Vec<DrawPrimitive>, Option<Rect>) {
    let mut stack = vec![layer];
    while let Some(current) = stack.pop() {
        for item in current.items() {
            match item {
                ItemRef::Shape(shape) => {
                    return (
                        shape.as_solid_fill().is_some(),
                        shape.primitives().collect(),
                        shape.coverage(),
                    );
                }
                ItemRef::Layer(child) | ItemRef::Leaf(child) => stack.push(child),
                ItemRef::Draw(_) | ItemRef::Text(_) | ItemRef::Run(_) => {}
            }
        }
    }
    (false, Vec::new(), None)
}

#[derive(Clone, Copy, PartialEq)]
enum BgKind {
    SrgbRect(Color),
    SrgbUniformRound(Color, f32),
    FloatChannel(Color),
    AsymmetricRound(Color),
    Transparent,
}

#[test]
fn background_transitions_between_solid_fill_and_chunked_shapes_stay_identical_to_fresh() {
    let slot: StateSlot<BgKind> = Rc::default();
    let handle = Rc::clone(&slot);
    let mut composition = run_test_composition(move || {
        let kind = cranpose_core::remember(|| {
            cranpose_core::mutableStateOf(BgKind::SrgbRect(Color::from_rgba_u8(20, 40, 60, 255)))
        })
        .with(|state| *state);
        handle.set(Some(kind));
        let modifier = match kind.value() {
            BgKind::SrgbRect(color) => Modifier::empty()
                .size(Size::new(80.0, 40.0))
                .background(color),
            BgKind::SrgbUniformRound(color, radius) => Modifier::empty()
                .size(Size::new(80.0, 40.0))
                .background(color)
                .rounded_corners(radius),
            BgKind::FloatChannel(color) => Modifier::empty()
                .size(Size::new(80.0, 40.0))
                .background(color),
            BgKind::AsymmetricRound(color) => Modifier::empty()
                .size(Size::new(80.0, 40.0))
                .background(color)
                .rounded_corner_shape(RoundedCornerShape::new(2.0, 4.0, 6.0, 8.0)),
            BgKind::Transparent => Modifier::empty()
                .size(Size::new(80.0, 40.0))
                .background(Color(0.0, 0.0, 0.0, 0.0)),
        };
        Box(modifier, BoxSpec::default(), || {});
    });
    let root = composition.root().expect("root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    scene.follow(RecordEvents::ALL);

    let state = slot.get().expect("state");
    let sequence = [
        (
            BgKind::SrgbRect(Color::from_rgba_u8(20, 40, 60, 255)),
            true,
            true,
        ),
        (
            BgKind::SrgbUniformRound(Color::from_rgba_u8(10, 200, 30, 128), 6.0),
            true,
            true,
        ),
        (
            BgKind::FloatChannel(Color(0.5, 0.25, 0.75, 1.0)),
            false,
            true,
        ),
        (
            BgKind::AsymmetricRound(Color::from_rgba_u8(255, 0, 0, 255)),
            false,
            true,
        ),
        (BgKind::Transparent, false, false),
        (
            BgKind::SrgbUniformRound(Color::from_rgba_u8(0, 128, 255, 255), 0.0),
            true,
            true,
        ),
        (
            BgKind::SrgbRect(Color::from_rgba_u8(100, 150, 200, 255)),
            true,
            true,
        ),
    ];

    for (next_kind, expect_solid, expect_non_empty) in sequence {
        state.set(next_kind);
        update_scene(&mut composition, root, VIEWPORT, &mut scene);
        let fresh = fresh_graph(&mut composition, root);
        assert_eq!(
            solid_rects(&scene),
            solid_rects(&fresh),
            "updated scene must paint identical rectangles to a fresh build"
        );
        let (is_solid, prims, coverage) =
            first_shape_primitives(scene.root_layer().expect("scene root"));
        assert_eq!(is_solid, expect_solid);
        assert_eq!(!prims.is_empty(), expect_non_empty);
        assert_eq!(coverage.is_some(), expect_non_empty);
        let (_, fresh_prims, fresh_coverage) =
            first_shape_primitives(fresh.root_layer().expect("fresh root"));
        assert_eq!(prims, fresh_prims);
        assert_eq!(coverage, fresh_coverage);
    }

    scene.trim();
    assert_eq!(
        solid_rects(&scene),
        solid_rects(&fresh_graph(&mut composition, root))
    );
}

#[test]
fn solid_background_gpu_record_matches_shape_recorder_bit_for_bit() {
    let cases = [
        (
            Rect {
                x: 0.0,
                y: 0.0,
                width: 120.0,
                height: 60.0,
            },
            None,
            Color::from_rgba_u8(32, 64, 96, 255),
        ),
        (
            Rect {
                x: 0.0,
                y: 0.0,
                width: 120.0,
                height: 60.0,
            },
            Some(CornerRadii::uniform(8.0)),
            Color::from_rgba_u8(255, 128, 0, 200),
        ),
        (
            Rect {
                x: 0.0,
                y: 0.0,
                width: 12.0,
                height: 12.0,
            },
            Some(CornerRadii::uniform(6.0)),
            Color::from_rgba_u8(0, 255, 128, 255),
        ),
    ];
    for (rect, radii, color) in cases {
        let mut recorder = cranpose_ui_graphics::ShapeRecorder::default();
        let span = recorder
            .push_solid_background_span(rect, radii, color)
            .expect("non-transparent background records");
        assert_eq!(span.1, rect);
        let (body, curve, seg) =
            cranpose_ui_graphics::ShapeRecorder::solid_background_record(rect, radii, color);
        let tables = recorder.tables();
        assert_eq!(tables.shapes.bodies()[0], body);
        assert_eq!(tables.shapes.curves()[0], curve);
        assert_eq!(tables.segments[0], seg);
        assert_eq!(
            seg.occluders,
            cranpose_ui_graphics::ShapeRecorder::solid_background_occludes(
                rect.width,
                rect.height,
                radii,
                color
            )
        );
    }
}

#[test]
fn owned_leaf_updates_cleanly_across_large_and_fractional_coordinates() {
    let offset_slot: StateSlot<(f32, f32)> = Rc::default();
    let handle = Rc::clone(&offset_slot);
    let mut composition = run_test_composition(move || {
        let offset =
            cranpose_core::remember(|| cranpose_core::mutableStateOf((12.5_f32, 8.25_f32)))
                .with(|state| *state);
        handle.set(Some(offset));
        let (dx, dy) = offset.value();
        Column(
            Modifier::empty().size(Size::new(3000.0, 3000.0)),
            ColumnSpec::default(),
            move || {
                Box(
                    Modifier::empty()
                        .offset(dx, dy)
                        .size(Size::new(24.0, 16.0))
                        .background(Color::from_rgba_u8(12, 34, 56, 255)),
                    BoxSpec::default(),
                    || {},
                );
            },
        );
    });
    let root = composition.root().expect("root");
    let mut scene = initial_graph(&mut composition, root, Size::new(3200.0, 3200.0));
    scene.follow(RecordEvents::ALL);

    let state = offset_slot.get().expect("offset state");
    for coords in [
        (12.5, 8.25),
        (2500.0, 2600.0),
        (1.0 / 3.0, 2.0 / 7.0),
        (100.0, 200.0),
        (-2500.0, 0.0),
        (0.0, 0.0),
    ] {
        state.set(coords);
        update_scene(
            &mut composition,
            root,
            Size::new(3200.0, 3200.0),
            &mut scene,
        );
        let fresh = fresh_graph(&mut composition, root);
        assert_eq!(
            solid_rects(&scene),
            solid_rects(&fresh),
            "leaf placement at {coords:?} must match fresh scene"
        );
    }
}

fn first_text_rect_and_clip(layer: LayerRef<'_>) -> Option<(Rect, Option<Rect>)> {
    let mut stack = vec![layer];
    while let Some(current) = stack.pop() {
        for item in current.items() {
            match item {
                ItemRef::Text(text) => return Some((text.rect(), text.clip())),
                ItemRef::Layer(child) | ItemRef::Leaf(child) => stack.push(child),
                ItemRef::Draw(_) | ItemRef::Shape(_) | ItemRef::Run(_) => {}
            }
        }
    }
    None
}

#[test]
fn padded_text_rect_and_clip_transitions_match_fresh_scene() {
    let pad_slot: StateSlot<(f32, f32, Option<f32>)> = Rc::default();
    let handle = Rc::clone(&pad_slot);
    let mut composition = run_test_composition(move || {
        let cfg = cranpose_core::remember(|| {
            cranpose_core::mutableStateOf((0.0_f32, 0.0_f32, None::<f32>))
        })
        .with(|state| *state);
        handle.set(Some(cfg));
        let (px, py, max_w) = cfg.value();
        let bg = Color::from_rgba_u8(20, 30, 40, 255);
        if let Some(width) = max_w {
            let modifier = Modifier::empty()
                .size(Size::new(width, 20.0))
                .background(bg)
                .padding_symmetric(px, py);
            let options = TextLayoutOptions {
                overflow: TextOverflow::Clip,
                max_lines: 1,
                ..Default::default()
            };
            TextWithOptions(
                "Compact text label".to_string(),
                modifier,
                TextStyle::default(),
                options.into(),
            );
        } else {
            let modifier = Modifier::empty().background(bg).padding_symmetric(px, py);
            Text("Compact text label", modifier, TextStyle::default());
        }
    });
    let root = composition.root().expect("root");
    let mut scene = initial_graph(&mut composition, root, VIEWPORT);
    scene.follow(RecordEvents::ALL);

    let state = pad_slot.get().expect("pad state");
    for cfg in [
        (0.0, 0.0, None),
        (12.0, 6.0, None),
        (8.0 * 0.2, 3.0 * 0.2, None),
        (1.0 / 3.0, 2.0 / 7.0, None),
        (12.0, 6.0, Some(48.0)),
        (0.0, 0.0, Some(32.0)),
        (0.0, 0.0, None),
    ] {
        state.set(cfg);
        update_scene(&mut composition, root, VIEWPORT, &mut scene);
        let fresh = fresh_graph(&mut composition, root);
        assert_eq!(
            first_text_rect_and_clip(scene.root_layer().expect("scene root")),
            first_text_rect_and_clip(fresh.root_layer().expect("fresh root")),
            "text rect & clip for {cfg:?} must match fresh scene"
        );
    }
}
