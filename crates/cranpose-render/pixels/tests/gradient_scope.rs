// A gradient lies in the coordinates of the scope that draws, as Compose lays
// a brush, whatever shape shows it.

use std::cell::RefCell;

use cranpose_app_shell::AppShell;
use cranpose_core::location_key;
use cranpose_render_pixels::PixelsRenderer;
use cranpose_ui::{Box, BoxSpec, Modifier};
use gradient_draws::{Case, SIDE};

#[path = "../../common/tests/support/gradient_draws.rs"]
mod gradient_draws;

// The rounding of the gradient and of its dither, in levels of 255.
const TOLERANCE: f32 = 3.0;

thread_local! {
    static CASE: RefCell<Option<Case>> = const { RefCell::new(None) };
}

#[test]
fn a_shape_shows_the_gradient_of_its_scope() {
    gradient_draws::check_all(
        &gradient_draws::PLACES,
        TOLERANCE,
        |point| point,
        |case| {
            CASE.set(Some(case));
            let mut shell = AppShell::new_with_size(
                PixelsRenderer::new(),
                location_key(file!(), line!(), column!()),
                || {
                    Box(
                        Modifier::empty().fill_max_size().draw_behind(|scope| {
                            if let Some(case) = CASE.with_borrow(Clone::clone) {
                                case.record(scope);
                            }
                        }),
                        BoxSpec::default(),
                        || {},
                    );
                },
                (SIDE, SIDE),
                (SIDE as f32, SIDE as f32),
            );
            shell.update();
            let mut frame = vec![0u8; (SIDE * SIDE * 4) as usize];
            shell
                .primary()
                .with_renderer(|renderer| renderer.draw(&mut frame, SIDE, SIDE));
            frame.into_iter().step_by(4).collect()
        },
    );
}
