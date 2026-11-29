use super::*;
use crate::{
    Sharpening, StereoMode, SuperSamplingPattern,
    space::{PanelKind, PanelSlot, Shape, Space, SurfaceOrigin, SurfacePicture},
};

// The panels in the order of their distance from the head, farthest first.
fn back_to_front(space: &Space, head: [f32; 3]) -> Vec<PanelSlot> {
    let mut slots = space.panels();
    sort_back_to_front(&mut slots, head);
    slots
}

// A desktop surface, 2 m wide, a meter ahead of the head, and a cursor panel 2 cm in front of it.
// Registering the cursor first makes the list order the wrong one.
fn desktop_and_cursor(cursor: Pose) -> Space {
    let space = Space::new();
    cranpose_testing::run_test_composition(|_| {
        let (cursor_panel, surface) = (space.new_panel(), space.new_panel());
        space.place(cursor_panel, [20.0, 20.0], Pose::IDENTITY, cursor);
        space.place_surface(
            surface,
            SurfacePicture {
                stereo_mode: StereoMode::Mono,
                sampling: SuperSamplingPattern::Pentagon,
                sharpening: Sharpening::None,
                source_rect: None,
                origin: SurfaceOrigin::Own,
            },
            [2000.0, 1125.0],
            Pose::IDENTITY,
            Pose::at([0.0, 0.0, -1.0]),
        );
    });
    space
}

#[test]
fn a_panel_in_front_of_a_surface_draws_after_it() {
    // At the corner of the surface the cursor's center is farther from the head than the
    // surface's center is.
    let corner = Pose::at([0.95, 0.5, -0.98]);
    let space = desktop_and_cursor(corner);
    let head = [0.0, 0.0, 0.0];
    let order = back_to_front(&space, head);
    assert!(matches!(order[0].kind, PanelKind::Surface(..)));
    assert_eq!(order[1].pose, corner);

    // The head on the other side of the surface sees the cursor behind it
    let behind = back_to_front(&space, [0.0, 0.0, -2.0]);
    assert_eq!(behind[0].pose, corner);
    assert!(matches!(behind[1].kind, PanelKind::Surface(..)));
}

// Registers a panel of `size` dp at `position`, facing +z. Returns its id.
fn put(space: &Space, shape: Shape, size: [f32; 2], position: [f32; 3]) -> u64 {
    let panel = space.new_panel();
    space.place(panel, size, Pose::IDENTITY, Pose::at(position));
    space.set_layer(panel.id, shape, 0);
    panel.id
}

// Registers a mono surface of `size` dp at `position`, facing +z. Returns its id.
fn put_surface(space: &Space, size: [f32; 2], position: [f32; 3]) -> u64 {
    let panel = space.new_panel();
    space.place_surface(
        panel,
        SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::Pentagon,
            sharpening: Sharpening::None,
            source_rect: None,
            origin: SurfaceOrigin::Own,
        },
        size,
        Pose::IDENTITY,
        Pose::at(position),
    );
    panel.id
}

// The ids of the panels in the order of their distance from the head, farthest first.
fn order(space: &Space, head: [f32; 3]) -> Vec<u64> {
    back_to_front(space, head)
        .iter()
        .map(|slot| slot.id)
        .collect()
}

// A space that shows curves, in which `scene` registers panels. The list order of the panels is
// not the order of their distances.
fn curved_scene(scene: impl FnOnce(&Space)) {
    let space = Space::new();
    space.set_curves_shown(true);
    cranpose_testing::run_test_composition(|_| scene(&space));
}

#[test]
fn curved_panels_draw_in_one_order_with_flat_panels_and_surfaces() {
    let curved = Shape::Curved { radius: 1.0 };
    // A curved panel 1 m ahead on a cylinder around the head, a flat panel in front of it and a
    // surface behind it
    curved_scene(|space| {
        let panel = put(space, curved, [2000.0, 1000.0], [0.0, 0.0, -1.0]);
        let near = put(space, Shape::Flat, [400.0, 300.0], [0.0, 0.0, -0.5]);
        let surface = put_surface(space, [1600.0, 900.0], [0.0, 0.0, -2.0]);
        assert_eq!(order(space, [0.0; 3]), [surface, panel, near]);
        // The head behind the surface sees them in the reverse order
        assert_eq!(order(space, [0.0, 0.0, -2.5]), [near, panel, surface]);
    });
    // A small curved panel at the corner of a large surface draws over it, as a flat one does,
    // although the corner lies farther from the head than the surface's center does
    curved_scene(|space| {
        let cursor = put(space, curved, [20.0, 20.0], [0.95, 0.5, -0.98]);
        let surface = put_surface(space, [2000.0, 1125.0], [0.0, 0.0, -1.0]);
        assert_eq!(order(space, [0.0; 3]), [surface, cursor]);
    });
    // A flat panel 3 cm in front of a curved panel of 0.4 m on a cylinder of 1 m stays in front
    // of it as the head steps aside
    curved_scene(|space| {
        let flat = put(space, Shape::Flat, [400.0, 300.0], [0.0, 0.0, -0.97]);
        let panel = put(space, curved, [400.0, 300.0], [0.0, 0.0, -1.0]);
        for x in [-0.2, 0.0, 0.2] {
            assert_eq!(order(space, [x, 0.0, 0.0]), [panel, flat], "head at {x} m");
        }
    });
}

#[test]
fn panels_in_front_of_a_wide_curved_surface_edge_stay_over_it_as_the_head_leans() {
    // A 3.0 m x 1.6875 m display on a 1.5 m cylinder centered at the origin, plus a cursor 4 mm
    // in front of its right edge (u = 0.9, angle = 0.8 rad), a flat overlay 4 cm in front facing
    // the head, and a flat panel behind the right wing.
    let radius = 1.5_f32;
    let angle = 0.8_f32;
    let at_r = |r: f32| [r * angle.sin(), 0.0, -r * angle.cos()];
    let cursor_pos = at_r(radius - 0.004);
    let overlay_pos = at_r(radius - 0.04);
    let behind_pos = at_r(radius + 0.2);

    curved_scene(|space| {
        let display = put_surface(space, [3000.0, 1687.5], [0.0, 0.0, -radius]);
        space.set_layer(display, Shape::Curved { radius }, 0);

        let cursor_panel = space.new_panel();
        let cursor_pose = Pose::facing(cursor_pos, [0.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        space.place(cursor_panel, [40.0, 40.0], Pose::IDENTITY, cursor_pose);

        let overlay_panel = space.new_panel();
        let overlay_pose = Pose::facing(overlay_pos, [-0.2, 0.0, 0.0], [0.0, 1.0, 0.0]);
        space.place_surface(
            overlay_panel,
            SurfacePicture {
                stereo_mode: StereoMode::Mono,
                sampling: SuperSamplingPattern::None,
                sharpening: Sharpening::Normal,
                source_rect: Some([0.7, 0.4, 0.9, 0.6]),
                origin: SurfaceOrigin::Own,
            },
            [480.0, 270.0],
            Pose::IDENTITY,
            overlay_pose,
        );

        let behind_wing = put(space, Shape::Flat, [300.0, 200.0], behind_pos);

        for head in [
            [-0.4, 0.0, 0.0],
            [-0.2, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [0.2, 0.0, 0.0],
            [0.4, 0.0, 0.0],
            [0.0, 0.0, 2.0],
        ] {
            let ids = order(space, head);
            let pos = |id| ids.iter().position(|&x| x == id).unwrap();
            assert!(
                pos(behind_wing) < pos(display),
                "behind wing must draw before display at {head:?}: {ids:?}"
            );
            assert!(
                pos(display) < pos(cursor_panel.id),
                "cursor must draw after display at {head:?}: {ids:?}"
            );
            assert!(
                pos(cursor_panel.id) < pos(overlay_panel.id),
                "overlay must draw after cursor at {head:?}: {ids:?}"
            );
        }

        // Standing behind the curved panel reverses the visibility order relative to the display.
        let behind_head = [0.0, 0.0, -3.0];
        let ids = order(space, behind_head);
        let pos = |id| ids.iter().position(|&x| x == id).unwrap();
        assert!(pos(overlay_panel.id) < pos(display), "{ids:?}");
        assert!(pos(cursor_panel.id) < pos(display), "{ids:?}");
        assert!(pos(display) < pos(behind_wing), "{ids:?}");
    });
}
