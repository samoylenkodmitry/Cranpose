// A picture larger than the window lies on a mesh. The mesh stands where its
// transform puts it, counted from the corner of the scene. The same picture
// without a mesh is centered on the room that it has.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use cranpose_app_shell::AppShell;
use cranpose_core::{MutableState, location_key, rememberMutableStateOf};
use cranpose_testing::robot::TestRenderer;
use cranpose_ui::{
    Box, BoxSpec, GraphicsLayer, Modifier, Point, Size,
    space::{Mat4, Material, Mesh, MeshSurface, Vec3},
};

const WINDOW: Size = Size {
    width: 200.0,
    height: 100.0,
};
const PICTURE: Size = Size {
    width: 400.0,
    height: 300.0,
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shown {
    OnMesh,
    InLayer,
    Plain,
}

fn shown(picture: Modifier, how: Shown) -> Modifier {
    match how {
        Shown::OnMesh => {
            let plane = Arc::new(Mesh::plane());
            picture.mesh_surface(move || MeshSurface {
                mesh: Arc::clone(&plane),
                transform: Mat4::scaling(Vec3::new(100.0, 75.0, 1.0))
                    .then(&Mat4::translation(Vec3::new(10.0, 20.0, 0.0))),
                material: Material::Unlit,
                casts_shadow: false,
                solid: true,
            })
        }
        Shown::InLayer => picture.graphics_layer(|| GraphicsLayer {
            alpha: 0.5,
            ..GraphicsLayer::DEFAULT
        }),
        Shown::Plain => picture,
    }
}

fn click_target(clicks: Rc<RefCell<Vec<Point>>>) {
    let target = Modifier::empty().fill_max_size();
    let target = target.clickable(move |point| clicks.borrow_mut().push(point));
    Box(target, BoxSpec::default(), || {});
}

#[test]
fn a_mesh_with_a_large_picture_stands_where_its_transform_puts_it() {
    let clicks: Rc<RefCell<Vec<Point>>> = Rc::default();
    let slot: Rc<RefCell<Option<MutableState<Shown>>>> = Rc::default();
    let (sink, seen) = (Rc::clone(&clicks), Rc::clone(&slot));
    let mut shell = AppShell::new(
        TestRenderer::default(),
        location_key(file!(), line!(), column!()),
        move || {
            let how = rememberMutableStateOf(|| Shown::OnMesh);
            seen.replace(Some(how));
            let sink = Rc::clone(&sink);
            let middle = Vec3::new(WINDOW.width * 0.5, WINDOW.height * 0.5, 0.0);
            Box(
                Modifier::empty()
                    .fill_max_size()
                    .scene3d(move || crate::scene_facing::facing(middle)),
                BoxSpec::default(),
                move || {
                    let sink = Rc::clone(&sink);
                    Box(
                        shown(Modifier::empty().required_size(PICTURE), how.get()),
                        BoxSpec::default(),
                        move || click_target(Rc::clone(&sink)),
                    );
                },
            );
        },
    );
    crate::test_window::size_window(&mut shell, WINDOW);
    let how = slot.borrow().expect("the scene composed");

    let mut millis = 16_i64;
    // From a mesh to a layer, to nothing and back, each to each.
    for next in [
        Shown::OnMesh,
        Shown::InLayer,
        Shown::OnMesh,
        Shown::Plain,
        Shown::OnMesh,
    ] {
        how.set(next);
        millis += 16;
        shell.update_at_frame_time_nanos(millis.unsigned_abs() * 1_000_000);
        shell.set_cursor_at_time(60.0, 45.0, Some(millis));
        shell.pointer_pressed_at_time(Some(millis));
        shell.pointer_released_at_position_time(60.0, 45.0, Some(millis + 8));
        let content = match next {
            // A quarter of its size, 10 to the right and 20 down.
            Shown::OnMesh => Point::new(200.0, 100.0),
            // 100 to the left of the window and 100 above it.
            Shown::InLayer | Shown::Plain => Point::new(160.0, 145.0),
        };
        let click = clicks
            .borrow_mut()
            .pop()
            .expect("the picture takes the click");
        assert!(
            (click.x - content.x).abs() < 0.5 && (click.y - content.y).abs() < 0.5,
            "{next:?}: a click lands on {click:?}, not {content:?}"
        );
    }
}
