use cranpose_render_common::graph::ProjectiveTransform;
use cranpose_ui_graphics::{GraphicsLayer, Rect};

use super::*;
use crate::{WgpuTextSystem, test_support::layer_node};

fn frontend() -> RendererFrontend {
    RendererFrontend::new(WgpuTextSystem::from_fonts(&[]).fonts().clone())
}

fn graph() -> LayerNode {
    layer_node(
        Rect {
            x: 0.0,
            y: 0.0,
            width: 240.0,
            height: 160.0,
        },
        ProjectiveTransform::default(),
        GraphicsLayer::default(),
        vec![],
    )
}

#[test]
fn build_without_graph_produces_no_packet() {
    let mut frontend = frontend();
    assert!(frontend.build_frame_packet(320, 240, 0, 0).is_none());
    assert_eq!(frontend.frame_sequence, 0);
}

#[test]
fn root_builds_packet_with_frame_scalars() {
    let mut frontend = frontend();
    frontend.scene.describe(&graph());
    frontend.root_scale = 2.0;

    let packet = frontend
        .build_frame_packet(320, 240, 0, 0)
        .expect("a graph collects into a packet");
    assert_eq!(packet.frame_id, 1);
    assert_eq!(packet.viewport, (320, 240));
    assert_eq!(packet.root_scale, 2.0);
    assert!(packet.root().children().is_empty());
    assert!(packet.overlay.is_none());

    let next = frontend
        .build_frame_packet_with_scale((320, 240, 1.0), 0, 0, PacketFor::Capture)
        .expect("second frame collects too");
    assert_eq!(next.frame_id, 2, "frame sequence must be monotone");
    assert_eq!(next.root_scale, 1.0, "explicit scale must win");
}

#[test]
fn dev_overlay_collects_into_packet() {
    let mut frontend = frontend();
    frontend.scene.describe(&graph());
    frontend.dev_overlay.describe(&graph());

    let packet = frontend
        .build_frame_packet(320, 240, 0, 0)
        .expect("a graph collects into a packet");
    let overlay = packet
        .overlay()
        .expect("the dev overlay is collected producer-side");
    assert!(overlay.children().is_empty());
}

fn solid_layer(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    color: cranpose_ui_graphics::Color,
) -> LayerNode {
    layer_node(
        Rect {
            x,
            y,
            width,
            height,
        },
        ProjectiveTransform::default(),
        GraphicsLayer::default(),
        vec![RenderNode::Primitive(
            cranpose_render_common::graph::PrimitiveEntry {
                phase: cranpose_render_common::graph::PrimitivePhase::BeforeChildren,
                node: cranpose_render_common::graph::PrimitiveNode::Draw(Box::new(
                    cranpose_render_common::graph::DrawPrimitiveNode {
                        primitive: cranpose_ui_graphics::DrawPrimitive::Rect {
                            rect: Rect {
                                x: 0.0,
                                y: 0.0,
                                width,
                                height,
                            },
                            brush: cranpose_ui_graphics::Brush::solid(color),
                            stroke: None,
                        },
                        clip: None,
                    },
                )),
            },
        )],
    )
}

#[test]
fn full_scene_walk_writes_target_directly_without_root_shown_buffer() {
    let mut frontend = frontend();
    let scene_at = |x: f32| {
        layer_node(
            Rect {
                x: 0.0,
                y: 0.0,
                width: 400.0,
                height: 300.0,
            },
            ProjectiveTransform::default(),
            GraphicsLayer::default(),
            vec![
                RenderNode::Layer(Box::new(solid_layer(
                    x,
                    10.0,
                    20.0,
                    20.0,
                    cranpose_ui_graphics::Color::RED,
                ))),
                RenderNode::Layer(Box::new(solid_layer(
                    220.0,
                    10.0,
                    30.0,
                    30.0,
                    cranpose_ui_graphics::Color::BLUE,
                ))),
            ],
        )
    };
    frontend.scene.describe(&scene_at(10.0));
    frontend.dev_overlay.describe(&solid_layer(
        0.0,
        0.0,
        12.0,
        12.0,
        cranpose_ui_graphics::Color::GREEN,
    ));

    let p1 = frontend
        .build_frame_packet(320, 240, 0, 0)
        .expect("first packet builds");
    assert!(p1.culled.is_none());
    assert_eq!(
        frontend.root_shown.capacity(),
        0,
        "full-scene walk writes directly into TargetState without allocating root_shown"
    );
    frontend.apply_returns(RenderReturns::drawn_in_place(p1));

    let p2 = frontend
        .build_frame_packet(400, 300, 0, 0)
        .expect("resized packet builds");
    assert!(p2.culled.is_none());
    assert_eq!(
        frontend.root_shown.capacity(),
        0,
        "uncullled resize walk still avoids allocating root_shown"
    );
    frontend.apply_returns(RenderReturns::drawn_in_place(p2));

    frontend.scene.describe(&scene_at(60.0));
    let p3 = frontend
        .build_frame_packet(400, 300, 0, 0)
        .expect("partial packet builds");
    assert!(
        p3.culled.is_some(),
        "small move after resize uses culled walk"
    );
    assert!(
        matches!(p3.damage.damage, Damage::Part(ref rects) if !rects.is_empty()),
        "direct full walk before update recorded exact areas for partial damage"
    );
    frontend.apply_returns(RenderReturns::drawn_in_place(p3));
}
