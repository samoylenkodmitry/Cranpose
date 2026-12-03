use std::sync::Arc;

use cranpose_render_common::graph::{LayerNode, RenderNode};
use cranpose_ui_graphics::{
    Brush, Color, CompositingStrategy, GraphicsLayer, Point, RUNTIME_SHADER_PRELUDE_WGSL,
    RenderEffect, RuntimeShader,
    space::{
        Camera, LayerSpace, Mat4, Material, Mesh, MeshSurface, MeshSurfaces, Multisample, Scene3d,
        Vec3,
    },
};
use support::clip_band::{self, CHILD, FRAME};

use crate::support;

/// Where a child sits when it is on show: inside the band.
const SHOWN: Point = Point { x: 40.0, y: 10.0 };
/// Where a child sits when the list has scrolled it out: wholly above the
/// band's top, with 60 of its rows still inside the frame.
const SCROLLED_OUT: Point = Point { x: 40.0, y: -140.0 };

/// A backdrop shader that paints red wherever it is composited, so the
/// composite's footprint is what the frame shows.
fn red_backdrop() -> RenderEffect {
    RenderEffect::runtime_shader(RuntimeShader::new(&format!(
        "{RUNTIME_SHADER_PRELUDE_WGSL}
         @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{
             return vec4<f32>(0.86, 0.12, 0.12, 1.0);
         }}"
    )))
}

/// A glass control the way the liquid widgets build one: a backdrop effect
/// under a layer that clips to its own bounds.
fn glass() -> GraphicsLayer {
    GraphicsLayer {
        clip: true,
        backdrop_effect: Some(red_backdrop()),
        ..GraphicsLayer::default()
    }
}

/// A glass control the list has scrolled wholly past its edge paints
/// nothing, the way its neighbours' fills do once they leave the list.
///
/// The control's own clip lies outside the list's, and a clip that meets
/// nothing must stay a clip: the frame's top rows are the tab bar above
/// the list, and a control drawn there is the bug.
#[test]
fn a_glass_control_scrolled_out_of_its_list_paints_nothing() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping clipped out layer: {err}");
            return;
        }
    };
    let shown = support::capture_graph(
        &mut renderer,
        &clip_band::page(glass(), SHOWN, vec![]),
        FRAME,
        FRAME,
    );
    let (_, inside) = clip_band::red_pixels(&shown.pixels);
    assert!(
        inside > 1000,
        "the glass control must paint inside the band when it is on show for this to test \
         anything, painted {inside} pixels"
    );

    let scrolled = support::capture_graph(
        &mut renderer,
        &clip_band::page(glass(), SCROLLED_OUT, vec![]),
        FRAME,
        FRAME,
    );
    let (above, inside) = clip_band::red_pixels(&scrolled.pixels);
    assert_eq!(
        (above, inside),
        (0, 0),
        "a glass control scrolled out of its list painted {above} pixels above the list and \
         {inside} inside it"
    );
}

fn scene_page(multisample: Multisample, placement: Point) -> LayerNode {
    let focal = 400.0;
    let middle = Vec3::new(CHILD.width * 0.5, CHILD.height * 0.5, 0.0);
    let camera = Camera::look_at(
        middle - Vec3::new(0.0, 0.0, focal),
        middle,
        Vec3::new(0.0, 1.0, 0.0),
        focal,
    );
    let scene_layer = GraphicsLayer {
        space: Some(Arc::new(LayerSpace::Scene(Scene3d {
            camera,
            light: None,
            eye: None,
            multisample,
        }))),
        ..GraphicsLayer::default()
    };
    let surface_layer = GraphicsLayer {
        space: Some(Arc::new(LayerSpace::Surface(MeshSurfaces::new(
            MeshSurface {
                mesh: Arc::new(Mesh::plane()),
                transform: Mat4::scaling(Vec3::new(CHILD.width, CHILD.height, 1.0)),
                material: Material::Unlit,
                casts_shadow: false,
                solid: true,
            },
            Vec::new(),
        )))),
        ..GraphicsLayer::default()
    };
    let surface_child = LayerNode {
        size: CHILD.size(),
        layer_bounds: Some(CHILD),
        graphics_layer: surface_layer.into(),
        children: vec![support::brush_rect(
            CHILD,
            Brush::solid(Color(0.86, 0.12, 0.12, 1.0)),
        )],
        ..Default::default()
    };
    clip_band::page(
        scene_layer,
        placement,
        vec![RenderNode::Layer(Box::new(surface_child))],
    )
}

#[test]
fn a_scene3d_scrolled_out_of_its_list_paints_nothing() {
    let captures: Vec<_> = {
        let mut renderer = match support::headless_renderer() {
            Ok(renderer) => renderer,
            Err(err) => {
                eprintln!("skipping clipped out scene3d: {err}");
                return;
            }
        };
        [Multisample::Off, Multisample::X4]
            .into_iter()
            .map(|multisample| {
                let shown = support::capture_graph(
                    &mut renderer,
                    &scene_page(multisample, SHOWN),
                    FRAME,
                    FRAME,
                );
                let scrolled = support::capture_graph(
                    &mut renderer,
                    &scene_page(multisample, SCROLLED_OUT),
                    FRAME,
                    FRAME,
                );
                (multisample, shown, scrolled)
            })
            .collect()
    };
    for (multisample, shown, scrolled) in captures {
        let (_, inside) = clip_band::red_pixels(&shown.pixels);
        assert!(
            inside > 1000,
            "the 3D scene must paint inside the band when shown ({multisample:?}), painted {inside}"
        );
        let (above, inside) = clip_band::red_pixels(&scrolled.pixels);
        assert_eq!(
            (above, inside),
            (0, 0),
            "a 3D scene scrolled out of its list ({multisample:?}) painted {above} above and \
             {inside} inside"
        );
    }
}

#[test]
fn an_isolated_layer_scrolled_out_of_its_list_paints_nothing() {
    let mut renderer = match support::headless_renderer() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping clipped out isolated layer: {err}");
            return;
        }
    };
    let isolated = || GraphicsLayer {
        compositing_strategy: CompositingStrategy::Offscreen,
        render_effect: Some(RenderEffect::blur(4.0)),
        ..GraphicsLayer::default()
    };
    let fill = || {
        vec![support::brush_rect(
            CHILD,
            Brush::solid(Color(0.86, 0.12, 0.12, 1.0)),
        )]
    };
    let shown = support::capture_graph(
        &mut renderer,
        &clip_band::page(isolated(), SHOWN, fill()),
        FRAME,
        FRAME,
    );
    let shown_blurs = renderer
        .last_frame_stats()
        .expect("frame stats")
        .blur_passes;
    let (_, inside) = clip_band::red_pixels(&shown.pixels);
    assert!(
        inside > 1000 && shown_blurs > 0,
        "isolated layer must render and blur when shown, painted {inside} pixels with {shown_blurs} blurs"
    );

    let scrolled = support::capture_graph(
        &mut renderer,
        &clip_band::page(isolated(), SCROLLED_OUT, fill()),
        FRAME,
        FRAME,
    );
    let scrolled_stats = renderer.last_frame_stats().expect("frame stats");
    let scrolled_blurs = scrolled_stats.blur_passes;
    let scrolled_isolated = scrolled_stats.isolated_layer_renders;
    drop(renderer);
    let (above, inside) = clip_band::red_pixels(&scrolled.pixels);
    assert_eq!(
        (above, inside, scrolled_blurs, scrolled_isolated),
        (0, 0, 0, 0),
        "isolated layer scrolled out of its clip must paint and render nothing"
    );
}
