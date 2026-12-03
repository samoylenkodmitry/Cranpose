use std::{cell::RefCell, rc::Rc, time::Duration};

use cranpose::{PointerButton, PointerEventKind};
use cranpose_core::{CompositionLocalProvider, MutableState, remember, rememberMutableStateOf};
use cranpose_testing::create_headless_robot_test;

use super::*;
use crate::{
    FollowMode, FollowTarget, FollowingSubspace, Hand, Pose, Ray, Recenter, SpatialCurvedRow,
    TrackedDimensions,
    aim::Aim,
    follow_origin::Poses,
    pointer_settings::PointerChoice,
    pointers::Pointers,
    pose::turn_degrees,
    space::{PanelKind, PanelSlot, Shape, Space, SurfaceKey, SurfaceOrigin, SurfacePicture},
    volume_pick::PickMeshes,
};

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
                    origin: SurfaceOrigin::Shared(SurfaceKey(0xBEEF)),
                };
                PlacedSurface(
                    picture,
                    SubspaceModifier::new()
                        .size(480.0, 270.0)
                        .offset(0.0, 0.0, 40.0),
                    |_, _| {},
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
            origin: SurfaceOrigin::Shared(SurfaceKey(0xBEEF)),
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
            origin: SurfaceOrigin::Shared(SurfaceKey(0xBEEF)),
        })
    );

    // Hiding the view removes its slot while keeping the owner slot intact.
    show_view.set(false);
    robot.wait_for_idle();
    let after = surfaces(&space);
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, shown[0].id);
}

type Seen = (PointerEventKind, [f32; 2], bool);

fn record(log: &Rc<RefCell<Vec<Seen>>>, event: &PointerEvent) {
    log.borrow_mut().push((
        event.kind,
        [event.position.x, event.position.y],
        event.buttons.contains(PointerButton::Primary),
    ));
}

fn assert_events(got: &[Seen], expected: &[Seen]) {
    assert_eq!(got.len(), expected.len(), "{got:?} != {expected:?}");
    for (a, b) in got.iter().zip(expected) {
        assert_eq!((a.0, a.2), (b.0, b.2));
        assert!((a.1[0] - b.1[0]).abs() < 0.1 && (a.1[1] - b.1[1]).abs() < 0.1);
    }
}

#[test]
fn a_ray_on_a_shared_surface_view_delivers_events_in_the_views_dp_without_reaching_the_owner() {
    let owner_seen: Rc<RefCell<Vec<Seen>>> = Rc::new(RefCell::new(Vec::new()));
    let view_seen: Rc<RefCell<Vec<Seen>>> = Rc::new(RefCell::new(Vec::new()));
    let held: Rc<RefCell<Option<Space>>> = Rc::new(RefCell::new(None));
    let (keep, owner_cb, view_cb) = (
        Rc::clone(&held),
        Rc::clone(&owner_seen),
        Rc::clone(&view_seen),
    );
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        keep.replace(Some(space.clone()));
        let (owner_cb, view_cb) = (Rc::clone(&owner_cb), Rc::clone(&view_cb));
        CompositionLocalProvider([local_space().provides(Some(space))], move || {
            let owner_cb = Rc::clone(&owner_cb);
            SpatialExternalSurface(
                StereoMode::Mono,
                SubspaceModifier::new().size(960.0, 540.0),
                SuperSamplingPattern::None,
                Sharpening::Normal,
                None,
                move |scope| {
                    let owner_cb = Rc::clone(&owner_cb);
                    scope.on_pointer_event(move |event| record(&owner_cb, &event));
                },
            );
            let view_cb = Rc::clone(&view_cb);
            PlacedSurface(
                SurfacePicture {
                    stereo_mode: StereoMode::Mono,
                    sampling: SuperSamplingPattern::None,
                    sharpening: Sharpening::Normal,
                    source_rect: Some([0.25, 0.25, 0.75, 0.75]),
                    origin: SurfaceOrigin::Shared(SurfaceKey(0xCAFE)),
                },
                SubspaceModifier::new()
                    .size(480.0, 270.0)
                    .offset(0.0, 0.0, 40.0),
                move |callbacks, placement| {
                    let view_cb = Rc::clone(&view_cb);
                    let scope = SpatialExternalSurfaceViewScope {
                        callbacks,
                        placement,
                    };
                    scope.on_pointer_event(move |event| record(&view_cb, &event));
                },
            );
        });
    });
    robot.wait_for_idle();
    let space = held.take().expect("the content composed");

    let mut pointers = Pointers::default();
    let picks = PickMeshes::default();
    let mut step = 0_u64;
    let mut frame = |x: f32, trigger: f32| {
        step += 1;
        let ray = Ray {
            origin: [x, 0.0, 0.0],
            direction: [0.0, 0.0, -1.0],
        };
        let aim = Aim::pulling(ray, Pose::at([x, 0.0, 0.0]), trigger);
        let panels = space.panels();
        pointers.update(
            [None, Some(aim)],
            Duration::from_millis(10 * step),
            (&panels, &picks),
            PointerChoice::default(),
        );
        for gesture in pointers.surface_events() {
            space.deliver_to_surface(gesture);
        }
        (owner_seen.take(), view_seen.take())
    };

    // The view stands 40 mm in front of the owner: aiming at the middle hits the view at 240x135 dp.
    let (owner_ev, view_ev) = frame(0.0, 0.0);
    assert!(owner_ev.is_empty(), "owner must not receive events on view");
    assert_events(
        &view_ev,
        &[(PointerEventKind::Enter, [240.0, 135.0], false)],
    );

    // Shifting 100 mm right inside the view delivers Move and Down in the view's dp.
    let (owner_ev, view_ev) = frame(0.1, 0.0);
    assert!(owner_ev.is_empty());
    assert_events(&view_ev, &[(PointerEventKind::Move, [340.0, 135.0], false)]);
    let (owner_ev, view_ev) = frame(0.1, 1.0);
    assert!(owner_ev.is_empty());
    assert_events(&view_ev, &[(PointerEventKind::Down, [340.0, 135.0], true)]);

    // Releasing and moving outside the view (x = +0.35 m) hands the ray back to the owner behind it.
    let (owner_ev, view_ev) = frame(0.1, 0.0);
    assert!(owner_ev.is_empty());
    assert_events(&view_ev, &[(PointerEventKind::Up, [340.0, 135.0], false)]);
    let (owner_ev, view_ev) = frame(0.35, 0.0);
    assert_events(&view_ev, &[(PointerEventKind::Exit, [340.0, 135.0], false)]);
    assert_events(
        &owner_ev,
        &[(PointerEventKind::Enter, [830.0, 270.0], false)],
    );
}

fn assert_surface(
    slot: &PanelSlot,
    size: [f32; 2],
    pos: [f32; 3],
    sharpening: Sharpening,
    source_rect: Option<[f32; 4]>,
) {
    assert_eq!(slot.size(), size);
    assert!(
        slot.pose
            .position
            .iter()
            .zip(pos)
            .all(|(a, b)| (a - b).abs() < 1e-5),
        "{:?} != {pos:?}",
        slot.pose.position
    );
    assert_eq!(
        slot.kind,
        PanelKind::Surface(SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::None,
            sharpening,
            source_rect,
            origin: SurfaceOrigin::Own,
        })
    );
}

#[test]
fn surface_placement_updates_pose_size_and_source_rect_without_recomposing() {
    let compositions = Rc::new(std::cell::Cell::new(0u32));
    let held: Rc<RefCell<Option<(Space, SurfacePlacement)>>> = Rc::new(RefCell::new(None));
    let (keep, count) = (Rc::clone(&held), Rc::clone(&compositions));
    let mut robot = create_headless_robot_test(500, 400, move || {
        count.set(count.get() + 1);
        let space = remember(Space::new).with(Clone::clone);
        let keep = Rc::clone(&keep);
        CompositionLocalProvider([local_space().provides(Some(space.clone()))], move || {
            let space = space.clone();
            let keep = Rc::clone(&keep);
            SpatialExternalSurface(
                StereoMode::Mono,
                SubspaceModifier::new().size(1600.0, 900.0),
                SuperSamplingPattern::None,
                Sharpening::Normal,
                None,
                move |scope| {
                    keep.replace(Some((space.clone(), scope.placement())));
                },
            );
        });
    });
    robot.wait_for_idle();
    let (space, placement) = held.take().expect("the content composed");
    let before = compositions.get();

    // Updating pose, size and source_rect through SurfacePlacement takes effect immediately and
    // triggers zero recompositions.
    let crop = Some([0.4, 0.4, 0.6, 0.6]);
    placement.set(Pose::at([0.2, 0.1, -0.4]), [960.0, 540.0], crop);
    robot.wait_for_idle();
    assert_eq!(compositions.get(), before);
    let shown = surfaces(&space);
    assert_eq!(shown.len(), 1);
    assert_surface(
        &shown[0],
        [960.0, 540.0],
        [0.2, 0.1, -1.4],
        Sharpening::Normal,
        crop,
    );

    // Individual setters also update without recomposing.
    placement.set_source_rect(None);
    placement.set_size(800.0, 450.0);
    placement.set_pose(Pose::at([0.0, 0.0, 0.0]));
    robot.wait_for_idle();
    assert_eq!(compositions.get(), before);
    let reset = surfaces(&space);
    assert_surface(
        &reset[0],
        [800.0, 450.0],
        [0.0, 0.0, -1.0],
        Sharpening::Normal,
        None,
    );
}

#[test]
fn surface_placement_survives_a_later_recomposition() {
    type Held = (Space, SurfacePlacement, MutableState<Sharpening>);
    let compositions = Rc::new(std::cell::Cell::new(0u32));
    let held: Rc<RefCell<Option<Held>>> = Rc::new(RefCell::new(None));
    let (keep, count) = (Rc::clone(&held), Rc::clone(&compositions));
    let mut robot = create_headless_robot_test(500, 400, move || {
        count.set(count.get() + 1);
        let space = remember(Space::new).with(Clone::clone);
        let sharpening = rememberMutableStateOf(|| Sharpening::Normal);
        let keep = Rc::clone(&keep);
        CompositionLocalProvider([local_space().provides(Some(space.clone()))], move || {
            let space = space.clone();
            let keep = Rc::clone(&keep);
            SpatialExternalSurface(
                StereoMode::Mono,
                SubspaceModifier::new()
                    .size(1600.0, 900.0)
                    .offset(0.0, 0.0, -500.0),
                SuperSamplingPattern::None,
                sharpening.get(),
                None,
                move |scope| {
                    keep.replace(Some((space.clone(), scope.placement(), sharpening)));
                },
            );
        });
    });
    robot.wait_for_idle();
    let (space, placement, sharpening) = held.take().expect("the content composed");

    let live_crop = Some([0.35, 0.25, 0.55, 0.45]);
    placement.set_pose(Pose::at([0.25, -0.15, -0.3]));
    placement.set_size(960.0, 540.0);
    placement.set_source_rect(live_crop);

    // Force a real recomposition of the surface composable with its original modifier and None crop.
    let before = compositions.get();
    sharpening.set(Sharpening::Quality);
    robot.wait_for_idle();
    assert!(compositions.get() > before, "recomposition must run");

    let shown = surfaces(&space);
    assert_eq!(shown.len(), 1);
    assert_surface(
        &shown[0],
        [960.0, 540.0],
        [0.25, -0.15, -1.3],
        Sharpening::Quality,
        live_crop,
    );
}

fn close_pose(a: Pose, b: Pose) -> bool {
    a.position
        .iter()
        .zip(b.position)
        .all(|(x, y)| (x - y).abs() < 1e-4)
        && a.rotate([0.0, 0.0, -1.0])
            .iter()
            .zip(b.rotate([0.0, 0.0, -1.0]))
            .all(|(x, y)| (x - y).abs() < 1e-4)
        && a.rotate([0.0, 1.0, 0.0])
            .iter()
            .zip(b.rotate([0.0, 1.0, 0.0]))
            .all(|(x, y)| (x - y).abs() < 1e-4)
}

#[test]
fn subspace_origin_tracks_following_subspace_recenter_and_removal() {
    type Held = (Space, SurfacePlacement, MutableState<bool>);
    let held: Rc<RefCell<Option<Held>>> = Rc::new(RefCell::new(None));
    let keep = Rc::clone(&held);
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        let show = rememberMutableStateOf(|| true);
        let keep = Rc::clone(&keep);
        CompositionLocalProvider([local_space().provides(Some(space.clone()))], move || {
            let space = space.clone();
            let keep = Rc::clone(&keep);
            FollowingSubspace(
                FollowTarget::View(FollowMode::Snap(TrackedDimensions::TranslationAndYaw)),
                move || {
                    if show.get() {
                        let space = space.clone();
                        let keep = Rc::clone(&keep);
                        SpatialExternalSurface(
                            StereoMode::Mono,
                            SubspaceModifier::new().size(1600.0, 900.0),
                            SuperSamplingPattern::None,
                            Sharpening::Normal,
                            None,
                            move |scope| {
                                keep.replace(Some((space.clone(), scope.placement(), show)));
                            },
                        );
                    }
                },
            );
        });
    });
    robot.wait_for_idle();
    let (space, placement, show) = held.take().expect("the content composed");

    // Before tracking, a view-following subspace starts at the default subspace origin.
    assert_eq!(
        placement.subspace_origin(),
        Some(Pose::at([0.0, 0.0, -1.0]))
    );

    // First tracked frame snaps translation and yaw (dropping pitch/roll) and offsets -1 m ahead.
    let head_one = Pose {
        position: [1.0, 1.6, 0.5],
        orientation: turn_degrees(20.0, 90.0, 5.0),
    };
    space.track(
        &Poses {
            head: Some(head_one),
            ..Poses::default()
        },
        Duration::from_secs(1),
        None,
    );
    let expected_one = Pose {
        position: [1.0, 1.6, 0.5],
        orientation: turn_degrees(0.0, 90.0, 0.0),
    }
    .then(&Pose::at([0.0, 0.0, -1.0]));
    let origin_one = placement.subspace_origin().expect("placed after snap");
    assert!(
        close_pose(origin_one, expected_one),
        "{origin_one:?} != {expected_one:?}"
    );

    // Further head motion without a recenter leaves the snapped origin unchanged.
    let head_two = Pose {
        position: [-0.5, 1.5, 2.0],
        orientation: turn_degrees(0.0, -45.0, 0.0),
    };
    space.track(
        &Poses {
            head: Some(head_two),
            ..Poses::default()
        },
        Duration::from_secs(2),
        None,
    );
    assert_eq!(placement.subspace_origin(), Some(origin_one));

    // A recenter re-snaps the subspace origin to the new head pose.
    let recenter = Recenter {
        change_time: Duration::from_secs(3),
        pose_in_previous_space: None,
    };
    space.track(
        &Poses {
            head: Some(head_two),
            ..Poses::default()
        },
        Duration::from_secs(3),
        Some(recenter),
    );
    let expected_two = Pose {
        position: head_two.position,
        orientation: turn_degrees(0.0, -45.0, 0.0),
    }
    .then(&Pose::at([0.0, 0.0, -1.0]));
    let origin_two = placement.subspace_origin().expect("placed after recenter");
    assert!(
        close_pose(origin_two, expected_two),
        "{origin_two:?} != {expected_two:?}"
    );

    // Removing the surface makes subspace_origin return None.
    show.set(false);
    robot.wait_for_idle();
    assert_eq!(placement.subspace_origin(), None);
}

#[test]
fn subspace_origin_is_none_while_a_following_subspace_has_no_place() {
    let held: Rc<RefCell<Option<(Space, SurfacePlacement)>>> = Rc::new(RefCell::new(None));
    let keep = Rc::clone(&held);
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        let keep = Rc::clone(&keep);
        CompositionLocalProvider([local_space().provides(Some(space.clone()))], move || {
            let space = space.clone();
            let keep = Rc::clone(&keep);
            FollowingSubspace(
                FollowTarget::Controller(Hand::Left, FollowMode::Tight(TrackedDimensions::All)),
                move || {
                    let space = space.clone();
                    let keep = Rc::clone(&keep);
                    SpatialExternalSurface(
                        StereoMode::Mono,
                        SubspaceModifier::new().size(400.0, 300.0),
                        SuperSamplingPattern::None,
                        Sharpening::None,
                        None,
                        move |scope| {
                            keep.replace(Some((space.clone(), scope.placement())));
                        },
                    );
                },
            );
        });
    });
    robot.wait_for_idle();
    let (space, placement) = held.take().expect("the content composed");

    // An untracked controller subspace has no place yet.
    assert_eq!(placement.subspace_origin(), None);

    // Tracking the controller gives the live origin; losing it returns None again.
    let hand_pose = Pose {
        position: [-0.3, 1.1, -0.4],
        orientation: turn_degrees(15.0, -25.0, 10.0),
    };
    space.track(
        &Poses {
            controllers: [Some(hand_pose), None],
            ..Poses::default()
        },
        Duration::from_secs(1),
        None,
    );
    assert_eq!(placement.subspace_origin(), Some(hand_pose));

    space.track(&Poses::default(), Duration::from_secs(2), None);
    assert_eq!(placement.subspace_origin(), None);
}

#[test]
fn curved_surface_toggles_in_place_and_falls_back_to_flat() {
    type Held = (Space, MutableState<Option<f32>>);
    let held: Rc<RefCell<Option<Held>>> = Rc::new(RefCell::new(None));
    let keep = Rc::clone(&held);
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        let radius = rememberMutableStateOf(|| Some(1500.0_f32));
        keep.replace(Some((space.clone(), radius)));
        CompositionLocalProvider([local_space().provides(Some(space))], move || {
            let mut modifier = SubspaceModifier::new()
                .size(3000.0, 1687.5)
                .offset(0.0, 0.0, -500.0);
            if let Some(r) = radius.get() {
                modifier = modifier.curved(r);
            }
            SpatialExternalSurface(
                StereoMode::Mono,
                modifier,
                SuperSamplingPattern::None,
                Sharpening::Normal,
                None,
                |_| {},
            );
        });
    });
    robot.wait_for_idle();
    let (space, radius) = held.take().expect("the content composed");

    let initial = surfaces(&space);
    assert_eq!(initial.len(), 1);
    let owner_id = initial[0].id;
    assert_eq!(
        initial[0].shape,
        Shape::Curved {
            radius: 1500.0 * crate::METERS_PER_DP,
        }
    );

    // A runtime without cylinder layers reports the same surface flat.
    space.set_curves_shown(false);
    assert_eq!(surfaces(&space)[0].shape, Shape::Flat);
    space.set_curves_shown(true);
    assert_eq!(
        surfaces(&space)[0].shape,
        Shape::Curved {
            radius: 1500.0 * crate::METERS_PER_DP,
        }
    );

    // Non-positive and non-finite radii produce a flat surface on the same panel id.
    for invalid in [0.0, -1000.0, f32::INFINITY, f32::NAN] {
        radius.set(Some(invalid));
        robot.wait_for_idle();
        let shown = surfaces(&space);
        assert_eq!(shown[0].id, owner_id);
        assert_eq!(shown[0].shape, Shape::Flat, "radius {invalid}");
    }

    // Toggling curved off keeps the same panel id and switches back cleanly.
    radius.set(None);
    robot.wait_for_idle();
    let flat = surfaces(&space);
    assert_eq!(flat[0].id, owner_id);
    assert_eq!(flat[0].shape, Shape::Flat);

    radius.set(Some(1350.0));
    robot.wait_for_idle();
    let curved_again = surfaces(&space);
    assert_eq!(curved_again[0].id, owner_id);
    assert_eq!(
        curved_again[0].shape,
        Shape::Curved {
            radius: 1350.0 * crate::METERS_PER_DP,
        }
    );
}

#[test]
fn ray_on_curved_surface_maps_along_arc_while_borrowed_view_stays_flat() {
    let held: Rc<RefCell<Option<Space>>> = Rc::new(RefCell::new(None));
    let seen: Rc<RefCell<Vec<Seen>>> = Rc::new(RefCell::new(Vec::new()));
    let (keep, cb) = (Rc::clone(&held), Rc::clone(&seen));
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        keep.replace(Some(space.clone()));
        let cb = Rc::clone(&cb);
        CompositionLocalProvider([local_space().provides(Some(space))], move || {
            let cb = Rc::clone(&cb);
            SpatialExternalSurface(
                StereoMode::Mono,
                SubspaceModifier::new()
                    .size(3000.0, 1687.5)
                    .offset(0.0, 0.0, -500.0)
                    .curved(1500.0),
                SuperSamplingPattern::None,
                Sharpening::Normal,
                None,
                move |scope| {
                    let cb = Rc::clone(&cb);
                    scope.on_pointer_event(move |event| record(&cb, &event));
                },
            );
            // A borrowed view without `.curved(...)` stays flat even while its owner is curved.
            PlacedSurface(
                SurfacePicture {
                    stereo_mode: StereoMode::Mono,
                    sampling: SuperSamplingPattern::None,
                    sharpening: Sharpening::Normal,
                    source_rect: Some([0.4, 0.4, 0.6, 0.6]),
                    origin: SurfaceOrigin::Shared(SurfaceKey(0x1234)),
                },
                SubspaceModifier::new()
                    .size(480.0, 270.0)
                    .offset(0.0, 0.0, 40.0),
                |_, _| {},
            );
        });
    });
    robot.wait_for_idle();
    let space = held.take().expect("the content composed");

    let initial = surfaces(&space);
    assert_eq!(initial.len(), 2);
    assert_eq!(
        initial[0].shape,
        Shape::Curved {
            radius: 1500.0 * crate::METERS_PER_DP,
        }
    );
    assert_eq!(initial[1].shape, Shape::Flat);

    // A ray from the cylinder axis (origin) 20 degrees right meets the 1.5 m cylinder at
    // 1.5 * 20 deg = 523.60 mm along the arc (flat tangent would be 545.96 mm).
    let yaw = 20.0_f32.to_radians();
    let ray = Ray {
        origin: [0.0; 3],
        direction: [yaw.sin(), 0.0, -yaw.cos()],
    };
    let mut pointers = Pointers::default();
    let picks = PickMeshes::default();
    let panels = space.panels();
    pointers.update(
        [None, Some(Aim::pulling(ray, Pose::IDENTITY, 0.0))],
        Duration::from_millis(10),
        (&panels, &picks),
        PointerChoice::default(),
    );
    for gesture in pointers.surface_events() {
        space.deliver_to_surface(gesture);
    }
    let expected_x = 1500.0 + 1500.0 * yaw;
    assert_events(
        &seen.take(),
        &[(PointerEventKind::Enter, [expected_x, 843.75], false)],
    );
}

#[test]
fn surface_inside_curved_row_curves_and_modifier_overrides_radius() {
    let held: Rc<RefCell<Option<Space>>> = Rc::new(RefCell::new(None));
    let keep = Rc::clone(&held);
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        keep.replace(Some(space.clone()));
        CompositionLocalProvider([local_space().provides(Some(space))], move || {
            SpatialCurvedRow(SubspaceModifier::new(), 1200.0, || {
                SpatialExternalSurface(
                    StereoMode::Mono,
                    SubspaceModifier::new().size(1000.0, 600.0),
                    SuperSamplingPattern::None,
                    Sharpening::None,
                    None,
                    |_| {},
                );
                SpatialExternalSurface(
                    StereoMode::Mono,
                    SubspaceModifier::new().size(1000.0, 600.0).curved(2000.0),
                    SuperSamplingPattern::None,
                    Sharpening::None,
                    None,
                    |_| {},
                );
                SpatialExternalSurface(
                    StereoMode::Mono,
                    SubspaceModifier::new().size(480.0, 270.0).curved(0.0),
                    SuperSamplingPattern::None,
                    Sharpening::None,
                    None,
                    |_| {},
                );
            });
        });
    });
    robot.wait_for_idle();
    let space = held.take().expect("the content composed");
    let shown = surfaces(&space);
    assert_eq!(shown.len(), 3);
    assert_eq!(
        shown[0].shape,
        Shape::Curved {
            radius: 1200.0 * crate::METERS_PER_DP,
        }
    );
    assert_eq!(
        shown[1].shape,
        Shape::Curved {
            radius: 2000.0 * crate::METERS_PER_DP,
        }
    );
    assert_eq!(shown[2].shape, Shape::Flat);
}
