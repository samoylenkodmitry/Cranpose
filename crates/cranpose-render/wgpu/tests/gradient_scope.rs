//! A gradient lies in the coordinates of the scope that draws, as Compose
//! lays a brush, whatever shape shows it.

use std::cell::{Cell, RefCell};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_render_common::{
    Renderer,
    graph::{DrawRunNode, PrimitivePhase, ProjectiveTransform, RenderNode},
};
use cranpose_ui::{Alignment, Box, BoxSpec, Modifier};
use cranpose_ui_graphics::{
    CommandRecording, DrawScope as _, DrawScopeDefault, GraphicsLayer, Point, Rect,
};

use crate::{
    gradient_draws::{self, Case, PLACES, SIDE},
    shared_test_support, support,
};

// The rounding of the gradient and of its dither, in levels of 255.
const TOLERANCE: f32 = 3.0;

thread_local! {
    static CASE: RefCell<Option<Case>> = const { RefCell::new(None) };
    static DRAWN: Cell<Option<MutableState<u32>>> = const { Cell::new(None) };
}

fn reds(pixels: &[u8]) -> Vec<u8> {
    pixels.iter().copied().step_by(4).collect()
}

// Checks a node whose corner lies at `corner` in a picture of `density`.
fn check(corner: Point, density: f32) {
    let (_lock, renderer) = match support::headless_renderer_parts_unencoded() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping gradient scopes: headless WGPU init failed: {err}");
            return;
        }
    };
    let mut shell = AppShell::new_with_size_and_density(
        renderer,
        location_key(file!(), line!(), column!()),
        move || {
            let drawn = rememberMutableStateOf(|| 0u32);
            DRAWN.set(Some(drawn));
            Box(
                Modifier::empty()
                    .offset(corner.x, corner.y)
                    .wrap_content_size(Alignment::TOP_START, true)
                    .size(gradient_draws::SIZE)
                    .draw_behind(move |scope| {
                        if drawn.value() == 0 {
                            return;
                        }
                        if let Some(case) = CASE.with_borrow(Clone::clone) {
                            case.record(scope);
                        }
                    }),
                BoxSpec::default(),
                || {},
            );
        },
        (SIDE, SIDE),
        (SIDE as f32 / density, SIDE as f32 / density),
        density,
    );
    let node_point = |at: Point| Point::new(at.x / density - corner.x, at.y / density - corner.y);
    gradient_draws::check_all(&PLACES, TOLERANCE, node_point, |case| {
        CASE.set(Some(case));
        shell.debug_enter_app_context(|| {
            let drawn = DRAWN.get().expect("the app is composed");
            drawn.set(drawn.value() + 1);
        });
        let (_, frame) = support::update_and_capture(&mut shell, SIDE, SIDE);
        reds(&frame.pixels)
    });
}

#[test]
fn a_shape_shows_the_gradient_of_its_scope() {
    check(Point::ZERO, 1.0);
}

#[test]
fn a_shape_of_a_moved_node_shows_the_gradient_of_its_scope_at_twice_the_pixels() {
    check(Point::new(-7.5, -4.5), 2.0);
}

#[test]
fn a_loose_primitive_keeps_the_gradient_of_the_scope_that_drew_it() {
    let mut renderer = match support::headless_renderer_unencoded() {
        Ok(renderer) => renderer,
        Err(err) => {
            eprintln!("skipping loose gradients: headless WGPU init failed: {err}");
            return;
        }
    };
    gradient_draws::check_all(
        &PLACES[..1],
        TOLERANCE,
        |point| point,
        |case| {
            let mut recording = CommandRecording::default();
            let mut scope = DrawScopeDefault::new(gradient_draws::SIZE, &mut recording);
            case.record(&mut scope);
            let node = DrawRunNode::new(PrimitivePhase::BeforeChildren, scope.into_primitives());
            renderer
                .scene_mut()
                .describe(&shared_test_support::layer_node(
                    Rect::from_size(gradient_draws::SIZE),
                    ProjectiveTransform::identity(),
                    GraphicsLayer::default(),
                    vec![RenderNode::DrawRun(node)],
                ));
            let captured = renderer
                .capture_frame(SIDE, SIDE)
                .unwrap_or_else(|err| panic!("capture failed: {err:?}"));
            reds(&captured.pixels)
        },
    );
}
