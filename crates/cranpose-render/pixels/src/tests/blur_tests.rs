use std::{cell::RefCell, rc::Rc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_macros::composable;
use cranpose_render_common::{
    graph::{
        DrawPrimitiveNode, LayerNode, PrimitiveEntry, PrimitiveNode, PrimitivePhase,
        ProjectiveTransform, RenderNode,
    },
    graph_scene::RenderDiagnostics,
    scene_store::SceneStore,
};
use cranpose_ui::{Box, BoxSpec, GlassMaterial, Modifier};
use cranpose_ui_graphics::{
    Brush, Color, CornerRadii, Dp, DrawPrimitive, GraphicsLayer, LayerShape, Rect, RenderEffect,
    RoundedCornerShape, RuntimeShader, Size, TileMode,
};

use super::{MAX_BLUR_RADIUS, blur_backdrop};
use crate::{
    Picture, PixelRect, PixelsRenderer, Rgb565Order,
    backdrop::{BackdropDraw, BackdropWork},
    draw::{ClearBackground, Target, TextRaster, draw_raster_scene},
    pipeline::build_raster_scene,
};

fn pixel(frame: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let idx = ((y * width + x) * 4) as usize;
    [frame[idx], frame[idx + 1], frame[idx + 2], frame[idx + 3]]
}

fn split_edge_buffer(width: u32, height: u32, split_x: u32) -> Vec<u8> {
    let mut frame = vec![0u8; (width * height * 4) as usize];
    for y in 0..height {
        for x in 0..width {
            let idx = ((y * width + x) * 4) as usize;
            let color = if x < split_x {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            };
            frame[idx..idx + 4].copy_from_slice(&color);
        }
    }
    frame
}

#[composable]
fn RoundedGlassScene(use_rounded: bool) {
    Box(
        Modifier::empty().width(80.0).height(60.0),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .width(40.0)
                    .height(60.0)
                    .background(Color(1.0, 0.0, 0.0, 1.0)),
                BoxSpec::default(),
                || {},
            );
            Box(
                Modifier::empty()
                    .offset(40.0, 0.0)
                    .width(40.0)
                    .height(60.0)
                    .background(Color(0.0, 0.0, 1.0, 1.0)),
                BoxSpec::default(),
                || {},
            );
            let glass = if use_rounded {
                Modifier::empty()
                    .offset(16.0, 12.0)
                    .width(48.0)
                    .height(36.0)
                    .glass_material(GlassMaterial {
                        blur_radius: Dp(8.0),
                        shape: RoundedCornerShape::uniform(12.0),
                        tint: Color::TRANSPARENT,
                    })
            } else {
                Modifier::empty()
                    .offset(16.0, 12.0)
                    .width(48.0)
                    .height(36.0)
                    .backdrop_blur(Dp(8.0))
            };
            Box(glass, BoxSpec::default(), || {});
        },
    );
}

#[test]
fn backdrop_blur_blurs_edge_inside_rounded_shape_and_preserves_corners() {
    let width = 80u32;
    let height = 60u32;
    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        || RoundedGlassScene(true),
        (width, height),
        (width as f32, height as f32),
        1.0,
    );
    let mut frame = vec![0u8; (width * height * 4) as usize];
    shell.update();
    shell
        .primary()
        .with_renderer(|renderer| renderer.draw(&mut frame, width, height));

    // Near the sharp red/blue edge inside the rounded rect, pixels must blend.
    let left_of_edge = pixel(&frame, width, 38, 30);
    let right_of_edge = pixel(&frame, width, 41, 30);
    assert!(
        left_of_edge[2] > 0 && left_of_edge[0] > left_of_edge[2],
        "expected red-dominant blend just left of edge, got {left_of_edge:?}"
    );
    assert!(
        right_of_edge[0] > 0 && right_of_edge[2] > right_of_edge[0],
        "expected blue-dominant blend just right of edge, got {right_of_edge:?}"
    );
    assert_eq!(left_of_edge[3], 255);
    assert_eq!(right_of_edge[3], 255);

    // Pixels inside the bounding box but outside the rounded corners stay sharp.
    assert_eq!(pixel(&frame, width, 16, 12), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, width, 63, 12), [0, 0, 255, 255]);
    assert_eq!(pixel(&frame, width, 16, 47), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, width, 63, 47), [0, 0, 255, 255]);

    // Outside the blur layer altogether stays crisp.
    assert_eq!(pixel(&frame, width, 39, 4), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, width, 40, 4), [0, 0, 255, 255]);

    // Rectangle `Modifier::backdrop_blur` blurs straight across the bounding box corners.
    let mut rect_shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        || RoundedGlassScene(false),
        (width, height),
        (width as f32, height as f32),
        1.0,
    );
    let mut rect_frame = vec![0u8; (width * height * 4) as usize];
    rect_shell.update();
    rect_shell
        .primary()
        .with_renderer(|renderer| renderer.draw(&mut rect_frame, width, height));
    let rect_mid = pixel(&rect_frame, width, 39, 12);
    assert!(
        rect_mid[0] > 0 && rect_mid[2] > 0,
        "rectangle backdrop blur should blur along its top edge, got {rect_mid:?}"
    );
}

#[test]
fn blur_then_shader_chain_renders_backdrop_blur() {
    let width = 80u32;
    let height = 60u32;
    let split = |x: f32, color: Color| {
        RenderNode::Primitive(PrimitiveEntry {
            phase: PrimitivePhase::BeforeChildren,
            node: PrimitiveNode::Draw(Box::new(DrawPrimitiveNode {
                primitive: DrawPrimitive::Rect {
                    rect: Rect {
                        x,
                        y: 0.0,
                        width: 40.0,
                        height: 60.0,
                    },
                    brush: Brush::solid(color),
                    stroke: None,
                },
                clip: None,
            })),
        })
    };
    let glass_effect = RenderEffect::blur_with_edge_treatment(8.0, TileMode::Mirror)
        .then(RenderEffect::runtime_shader(RuntimeShader::new("// glass")));
    let root = LayerNode {
        size: Size::new(width as f32, height as f32),
        children: vec![
            split(0.0, Color(1.0, 0.0, 0.0, 1.0)),
            split(40.0, Color(0.0, 0.0, 1.0, 1.0)),
            RenderNode::Layer(Box::new(LayerNode {
                size: Size::new(48.0, 36.0),
                transform_to_parent: ProjectiveTransform::translation(16.0, 12.0),
                clip_to_bounds: true,
                graphics_layer: GraphicsLayer {
                    backdrop_effect: Some(glass_effect),
                    shape: LayerShape::Rounded(RoundedCornerShape::uniform(12.0)),
                    clip: true,
                    ..Default::default()
                }
                .into(),
                ..Default::default()
            })),
        ],
        ..Default::default()
    };

    let diagnostics = RenderDiagnostics::new();
    let text = TextRaster::new(Default::default());
    let store = SceneStore::from_layer(&root);
    let raster = cranpose_ui::AppContext::new()
        .enter(|| build_raster_scene(&store, &diagnostics, 1.0, &text));
    let mut frame = vec![0u8; (width * height * 4) as usize];
    draw_raster_scene(
        &mut frame,
        width,
        height,
        &raster,
        &diagnostics,
        &text,
        ClearBackground::Default,
    );

    let blurred = pixel(&frame, width, 39, 30);
    assert!(
        blurred[0] > 0 && blurred[2] > 0,
        "Blur.then(Shader) should blur the backdrop inside the layer, got {blurred:?}"
    );
    assert_eq!(pixel(&frame, width, 16, 12), [255, 0, 0, 255]);
    assert_eq!(pixel(&frame, width, 63, 47), [0, 0, 255, 255]);
}

type Step = Rc<RefCell<Option<MutableState<u32>>>>;

#[composable]
fn PartialDamageBlurScene(captured: Step) {
    let step = rememberMutableStateOf(|| 0u32);
    *captured.borrow_mut() = Some(step);
    let n = step.value();
    let patch_color = match n % 3 {
        0 => Color(0.0, 0.0, 1.0, 1.0),
        1 => Color(0.0, 1.0, 0.0, 1.0),
        _ => Color(1.0, 1.0, 0.0, 1.0),
    };
    Box(
        Modifier::empty().width(120.0).height(80.0),
        BoxSpec::default(),
        move || {
            Box(
                Modifier::empty()
                    .width(50.0)
                    .height(80.0)
                    .background(Color(1.0, 0.0, 0.0, 1.0)),
                BoxSpec::default(),
                || {},
            );
            Box(
                Modifier::empty()
                    .offset(50.0, 0.0)
                    .width(70.0)
                    .height(80.0)
                    .background(Color(0.0, 0.0, 1.0, 1.0)),
                BoxSpec::default(),
                || {},
            );
            // Mutates strictly outside the first blur rect yet inside its sample radius.
            Box(
                Modifier::empty()
                    .offset(66.0, 24.0)
                    .width(6.0)
                    .height(20.0)
                    .background(patch_color),
                BoxSpec::default(),
                || {},
            );
            Box(
                Modifier::empty()
                    .offset(24.0 + if n >= 3 { 4.0 } else { 0.0 }, 18.0)
                    .width(40.0)
                    .height(34.0)
                    .glass_material(GlassMaterial {
                        blur_radius: Dp(10.0),
                        shape: RoundedCornerShape::uniform(10.0),
                        tint: Color::TRANSPARENT,
                    }),
                BoxSpec::default(),
                || {},
            );
            // Second overlapping blur exercises fixed-point damage expansion.
            Box(
                Modifier::empty()
                    .offset(10.0, 32.0)
                    .width(28.0)
                    .height(26.0)
                    .backdrop_blur(Dp(8.0)),
                BoxSpec::default(),
                || {},
            );
        },
    );
}

#[test]
fn partial_damage_matches_full_redraw_across_backdrop_blur() {
    let width = 120u32;
    let height = 80u32;
    let bytes = (width * height * 4) as usize;
    let captured: Step = Rc::new(RefCell::new(None));
    let captured_in_ui = Rc::clone(&captured);

    let mut shell = AppShell::new_with_size_and_density(
        PixelsRenderer::new(),
        location_key(file!(), line!(), column!()),
        move || PartialDamageBlurScene(Rc::clone(&captured_in_ui)),
        (width, height),
        (width as f32, height as f32),
        1.0,
    );

    let mut picture = Picture::default();
    let mut areas = Vec::new();
    let mut kept = vec![0u8; bytes];
    let mut full = vec![0u8; bytes];

    for step in 0..5u32 {
        if step > 0 {
            captured.borrow().expect("state").set(step);
        }
        shell.update();
        shell.primary().with_renderer(|renderer| {
            renderer.update_picture(&mut picture, width, height, 1.0, &mut areas);
            for &area in &areas {
                renderer.draw_picture_area_in_frame(&picture, area, &mut kept, width);
            }
            renderer.draw(&mut full, width, height);
        });
        assert_eq!(
            kept, full,
            "step {step}: partial-damage update must match full redraw across backdrop blur; areas={areas:?}"
        );
    }

    // 16-bit target keeps the no-op backdrop blur fallback without panicking.
    let mut rgb565 = vec![0u16; (width * height) as usize];
    shell.primary().with_renderer(|renderer| {
        renderer.draw_picture_area_rgb565(
            &picture,
            PixelRect {
                x: 0,
                y: 0,
                width,
                height,
            },
            &mut rgb565,
            Rgb565Order::LittleEndian,
        );
    });
}

#[test]
fn huge_and_degenerate_blur_radii_clamp_safely() {
    let width = 64u32;
    let height = 32u32;
    let run = |radius: f32, radii: Option<CornerRadii>| {
        let mut frame = split_edge_buffer(width, height, 32);
        let mut target = Target {
            pixels: frame.as_chunks_mut::<4>().0,
            left: 0,
            top: 0,
            width,
            height,
            stride: width,
        };
        blur_backdrop(
            &mut target,
            &BackdropDraw {
                rect: Rect {
                    x: 8.0,
                    y: 4.0,
                    width: 48.0,
                    height: 24.0,
                },
                snap_anchor: None,
                radii,
                clip: None,
                work: BackdropWork::Blur {
                    radius_x: radius,
                    radius_y: radius,
                },
            },
        );
        frame
    };

    let original = split_edge_buffer(width, height, 32);
    assert_eq!(run(0.0, None), original);
    assert_eq!(run(-8.0, None), original);
    assert_eq!(run(f32::NAN, None), original);

    let max = run(MAX_BLUR_RADIUS as f32, Some(CornerRadii::uniform(6.0)));
    let huge = run(500.0, Some(CornerRadii::uniform(6.0)));
    assert_eq!(huge, max, "radii past MAX_BLUR_RADIUS must clamp cleanly");
    assert_ne!(max, original);
}
