// The stage the copies stand on: a scene whose camera shows the plane z = 0
// at its own size.

use std::{cell::Cell, rc::Rc};

use cranpose_ui::{
    composable,
    space::{Camera, Multisample, Scene3d, Vec3},
    Box, BoxSpec, Modifier, Point, PointerInputScope, Size,
};

// The camera's field of view up and down, in radians. The copies lie nearly
// flat, so a narrow one keeps them all at their size.
const FIELD_OF_VIEW: f32 = 0.42;

// Where the stage lies in the window's content, once a pointer event on it
// told.
#[derive(Clone, Default)]
pub(super) struct StageOrigin(Rc<Cell<Option<Point>>>);

impl StageOrigin {
    pub(super) fn get(&self) -> Option<Point> {
        self.0.get()
    }
}

#[composable(no_skip)]
pub(super) fn Stage(size: Size, origin: StageOrigin, content: impl FnMut() + 'static) {
    Box(
        Modifier::empty()
            .size(size)
            .pointer_input((), move |scope: PointerInputScope| {
                let origin = origin.clone();
                async move { watch(scope, origin).await }
            })
            .scene3d(move || Scene3d {
                camera: camera(size),
                light: None,
                eye: None,
                multisample: Multisample::Off,
            }),
        BoxSpec::default(),
        content,
    );
}

async fn watch(scope: PointerInputScope, origin: StageOrigin) {
    scope
        .await_pointer_event_scope(|scope| async move {
            loop {
                let event = scope.await_pointer_event().await;
                origin.0.set(Some(Point::new(
                    event.global_position.x - event.position.x,
                    event.global_position.y - event.position.y,
                )));
            }
        })
        .await;
}

fn camera(size: Size) -> Camera {
    let away = Camera::focal_length_for(size.height.max(1.0), FIELD_OF_VIEW);
    let middle = Vec3::new(size.width * 0.5, size.height * 0.5, 0.0);
    Camera::look_at(
        middle - Vec3::new(0.0, 0.0, away),
        middle,
        Vec3::new(0.0, 1.0, 0.0),
        away,
    )
}
