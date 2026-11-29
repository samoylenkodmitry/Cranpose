use std::{cell::RefCell, rc::Rc};

use cranpose_core::{CompositionLocalProvider, MutableState, remember, rememberMutableStateOf};
use cranpose_testing::create_headless_robot_test;

use super::*;
use crate::space::{PanelKind, PanelSlot, SurfacePicture};

// The surface panels of `space` as the headset's compositor gets them.
fn surfaces(space: &Space) -> Vec<PanelSlot> {
    space
        .panels()
        .into_iter()
        .filter(|slot| matches!(slot.kind, PanelKind::Surface(..)))
        .collect()
}

#[test]
fn the_compositor_gets_the_surfaces_place_size_sampling_and_sharpening_and_each_change_of_them() {
    type Held = (
        Space,
        MutableState<SuperSamplingPattern>,
        MutableState<Sharpening>,
        MutableState<f32>,
    );
    let held: Rc<RefCell<Option<Held>>> = Rc::new(RefCell::new(None));
    let keep = Rc::clone(&held);
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        let pattern = rememberMutableStateOf(|| SuperSamplingPattern::None);
        let sharpening = rememberMutableStateOf(|| Sharpening::None);
        let width = rememberMutableStateOf(|| 1600.0);
        keep.replace(Some((space.clone(), pattern, sharpening, width)));
        CompositionLocalProvider([local_space().provides(Some(space))], move || {
            let modifier = SubspaceModifier::new()
                .size(width.get(), 900.0)
                .offset(0.0, 200.0, -500.0);
            SpatialExternalSurface(
                StereoMode::Mono,
                modifier,
                pattern.get(),
                sharpening.get(),
                |_| {},
            );
        });
    });
    robot.wait_for_idle();
    let (space, pattern, sharpening, width) = held.take().expect("the content composed");
    let shown = surfaces(&space);
    assert_eq!(shown.len(), 1);
    assert_eq!(
        shown[0].kind,
        PanelKind::Surface(SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::None,
            sharpening: Sharpening::None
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

    // A new pattern reaches the same panel at the next frame, and so do a new sharpening and a new
    // size
    pattern.set(SuperSamplingPattern::Pentagon);
    sharpening.set(Sharpening::Quality);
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
            sharpening: Sharpening::Quality
        })
    );
    assert_eq!(changed[0].size(), [1200.0, 900.0]);

    // The sharpening changes alone, as a test of one setting after another does
    sharpening.set(Sharpening::Normal);
    robot.wait_for_idle();
    let sharpened = surfaces(&space);
    assert_eq!(sharpened.len(), 1);
    assert_eq!(sharpened[0].id, shown[0].id);
    assert_eq!(
        sharpened[0].kind,
        PanelKind::Surface(SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::Pentagon,
            sharpening: Sharpening::Normal
        })
    );
}
