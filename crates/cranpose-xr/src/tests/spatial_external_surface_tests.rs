use std::{cell::RefCell, rc::Rc};

use cranpose_core::{CompositionLocalProvider, MutableState, remember, rememberMutableStateOf};
use cranpose_testing::create_headless_robot_test;

use super::*;
use crate::space::{PanelKind, PanelSlot, Space, SurfaceOrigin, SurfacePicture};

// The surface panels of `space` as the headset's compositor gets them.
fn surfaces(space: &Space) -> Vec<PanelSlot> {
    space
        .panels()
        .into_iter()
        .filter(|slot| matches!(slot.kind, PanelKind::Surface(..)))
        .collect()
}

#[test]
fn the_compositor_gets_the_surfaces_place_size_sampling_sharpening_and_source_rect() {
    type Held = (
        Space,
        MutableState<SuperSamplingPattern>,
        MutableState<Sharpening>,
        MutableState<Option<[f32; 4]>>,
        MutableState<f32>,
    );
    let held: Rc<RefCell<Option<Held>>> = Rc::new(RefCell::new(None));
    let keep = Rc::clone(&held);
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        let pattern = rememberMutableStateOf(|| SuperSamplingPattern::None);
        let sharpening = rememberMutableStateOf(|| Sharpening::None);
        let source_rect = rememberMutableStateOf(|| None::<[f32; 4]>);
        let width = rememberMutableStateOf(|| 1600.0);
        keep.replace(Some((
            space.clone(),
            pattern,
            sharpening,
            source_rect,
            width,
        )));
        CompositionLocalProvider([local_space().provides(Some(space))], move || {
            let modifier = SubspaceModifier::new()
                .size(width.get(), 900.0)
                .offset(0.0, 200.0, -500.0);
            SpatialExternalSurface(
                StereoMode::Mono,
                modifier,
                pattern.get(),
                sharpening.get(),
                source_rect.get(),
                |_| {},
            );
        });
    });
    robot.wait_for_idle();
    let (space, pattern, sharpening, source_rect, width) =
        held.take().expect("the content composed");
    let shown = surfaces(&space);
    assert_eq!(shown.len(), 1);
    assert_eq!(
        shown[0].kind,
        PanelKind::Surface(SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::None,
            sharpening: Sharpening::None,
            source_rect: None,
            origin: SurfaceOrigin::Own,
        })
    );
    assert_eq!(shown[0].size(), [1600.0, 900.0]);
    // The offset is in dp from the place of a panel with no offset, a meter ahead
    let at = shown[0].pose.position;
    let expected = [0.0, 0.2, -1.5];
    assert!(
        at.iter()
            .zip(expected)
            .all(|(at, expected)| (at - expected).abs() < 1e-5),
        "{at:?}"
    );

    // A new pattern, sharpening, source_rect and size reach the same panel at the next frame.
    let crop = Some([0.25, 0.25, 0.75, 0.75]);
    pattern.set(SuperSamplingPattern::Pentagon);
    sharpening.set(Sharpening::Quality);
    source_rect.set(crop);
    width.set(1200.0);
    robot.wait_for_idle();
    let changed = surfaces(&space);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].id, shown[0].id);
    assert_eq!(
        changed[0].kind,
        PanelKind::Surface(SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::Pentagon,
            sharpening: Sharpening::Quality,
            source_rect: crop,
            origin: SurfaceOrigin::Own,
        })
    );
    assert_eq!(changed[0].size(), [1200.0, 900.0]);

    // Clearing source_rect and changing sharpening alone updates the same panel in place.
    sharpening.set(Sharpening::Normal);
    source_rect.set(None);
    robot.wait_for_idle();
    let sharpened = surfaces(&space);
    assert_eq!(sharpened.len(), 1);
    assert_eq!(sharpened[0].id, shown[0].id);
    assert_eq!(
        sharpened[0].kind,
        PanelKind::Surface(SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::Pentagon,
            sharpening: Sharpening::Normal,
            source_rect: None,
            origin: SurfaceOrigin::Own,
        })
    );
}

#[test]
fn a_shared_surface_view_registers_its_own_crop_and_leaves_with_its_composable() {
    type Held = (Space, MutableState<bool>, MutableState<Option<[f32; 4]>>);
    let held: Rc<RefCell<Option<Held>>> = Rc::new(RefCell::new(None));
    let keep = Rc::clone(&held);
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        let show_view = rememberMutableStateOf(|| true);
        let crop = rememberMutableStateOf(|| Some([0.2, 0.3, 0.4, 0.5]));
        keep.replace(Some((space.clone(), show_view, crop)));
        CompositionLocalProvider([local_space().provides(Some(space))], move || {
            SpatialExternalSurface(
                StereoMode::Mono,
                SubspaceModifier::new().size(1600.0, 900.0),
                SuperSamplingPattern::None,
                Sharpening::Normal,
                None,
                |_| {},
            );
            if show_view.get() {
                let picture = SurfacePicture {
                    stereo_mode: StereoMode::Mono,
                    sampling: SuperSamplingPattern::None,
                    sharpening: Sharpening::Normal,
                    source_rect: crop.get(),
                    origin: SurfaceOrigin::Shared(0xBEEF),
                };
                PlacedSurface(
                    picture,
                    SubspaceModifier::new()
                        .size(480.0, 270.0)
                        .offset(0.0, 0.0, 40.0),
                    |_| {},
                );
            }
        });
    });
    robot.wait_for_idle();
    let (space, show_view, crop) = held.take().expect("the content composed");
    let shown = surfaces(&space);
    assert_eq!(shown.len(), 2);
    assert_eq!(
        shown[1].kind,
        PanelKind::Surface(SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::None,
            sharpening: Sharpening::Normal,
            source_rect: Some([0.2, 0.3, 0.4, 0.5]),
            origin: SurfaceOrigin::Shared(0xBEEF),
        })
    );

    // Updating crop reaches the same view slot.
    crop.set(Some([0.3, 0.4, 0.5, 0.6]));
    robot.wait_for_idle();
    let moved = surfaces(&space);
    assert_eq!(moved.len(), 2);
    assert_eq!(moved[1].id, shown[1].id);
    assert_eq!(
        moved[1].kind,
        PanelKind::Surface(SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::None,
            sharpening: Sharpening::Normal,
            source_rect: Some([0.3, 0.4, 0.5, 0.6]),
            origin: SurfaceOrigin::Shared(0xBEEF),
        })
    );

    // Hiding the view removes its slot while keeping the owner slot intact.
    show_view.set(false);
    robot.wait_for_idle();
    let after = surfaces(&space);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, shown[0].id);
}
