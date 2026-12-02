use std::{cell::RefCell, rc::Rc, time::Duration};

use cranpose::{ImageBitmap, PointerEventKind};
use cranpose_core::{CompositionLocalProvider, MutableState, remember, rememberMutableStateOf};
use cranpose_testing::create_headless_robot_test;

use super::*;
use crate::{
    Pose, Ray,
    aim::Aim,
    pointer_settings::PointerChoice,
    pointers::Pointers,
    space::{ImagePicture, PanelKind, PanelSlot, Shape, Space},
    volume_pick::PickMeshes,
};

fn solid_bitmap(width: u32, height: u32, rgba: [u8; 4]) -> ImageBitmap {
    let pixels = rgba.repeat((width * height) as usize);
    ImageBitmap::from_rgba8(width, height, pixels).expect("bitmap")
}

fn images(space: &Space) -> Vec<PanelSlot> {
    space
        .panels()
        .into_iter()
        .filter(|slot| matches!(slot.kind, PanelKind::Image(..)))
        .collect()
}

#[test]
fn spatial_image_registers_native_layer_without_atlas_footprint_and_updates_filters() {
    type Held = (
        Space,
        MutableState<ImageBitmap>,
        MutableState<SuperSamplingPattern>,
        MutableState<Sharpening>,
        MutableState<f32>,
    );
    let first = solid_bitmap(1200, 800, [255, 255, 255, 200]);
    let second = solid_bitmap(640, 480, [10, 20, 30, 255]);
    let first_id = first.id();
    let second_id = second.id();
    let held: Rc<RefCell<Option<Held>>> = Rc::new(RefCell::new(None));
    let keep = Rc::clone(&held);
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        let first_clone = first.clone();
        let bitmap = rememberMutableStateOf(move || first_clone);
        let sampling = rememberMutableStateOf(|| SuperSamplingPattern::None);
        let sharpening = rememberMutableStateOf(|| Sharpening::Normal);
        let width = rememberMutableStateOf(|| 600.0);
        keep.replace(Some((space.clone(), bitmap, sampling, sharpening, width)));
        CompositionLocalProvider([local_space().provides(Some(space))], move || {
            let modifier = SubspaceModifier::new()
                .size(width.get(), 400.0)
                .curved(1500.0)
                .layer_priority(5);
            SpatialImage(
                bitmap.get(),
                modifier,
                sampling.get(),
                sharpening.get(),
                |_| {},
            );
        });
    });
    robot.wait_for_idle();
    let (space, bitmap, sampling, sharpening, width) = held.take().expect("composed");
    let shown = images(&space);
    assert_eq!(shown.len(), 1);
    assert_eq!(
        shown[0].kind,
        PanelKind::Image(ImagePicture {
            bitmap_id: first_id,
            size: [1200, 800],
            opaque: false,
            sampling: SuperSamplingPattern::None,
            sharpening: Sharpening::Normal,
        })
    );
    assert_eq!(shown[0].size(), [600.0, 400.0]);
    assert!(
        matches!(shown[0].shape, Shape::Curved { radius } if (radius - 1.5).abs() < 1e-5),
        "{:?}",
        shown[0].shape
    );
    assert_eq!(shown[0].priority, 5);
    assert_eq!(space.atlas_size(), [0.0, 0.0]);
    assert_eq!(space.image(shown[0].id).map(|b| b.id()), Some(first_id));

    bitmap.set(second);
    sampling.set(SuperSamplingPattern::Pentagon);
    sharpening.set(Sharpening::Quality);
    width.set(900.0);
    robot.wait_for_idle();
    let changed = images(&space);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].id, shown[0].id);
    assert_eq!(changed[0].size(), [900.0, 400.0]);
    assert_eq!(
        changed[0].kind,
        PanelKind::Image(ImagePicture {
            bitmap_id: second_id,
            size: [640, 480],
            opaque: true,
            sampling: SuperSamplingPattern::Pentagon,
            sharpening: Sharpening::Quality,
        })
    );
    assert_eq!(space.image(changed[0].id).map(|b| b.id()), Some(second_id));
}

#[test]
fn spatial_image_delivers_ray_pointer_events_and_cleans_up_on_removal() {
    type Held = (Space, MutableState<bool>);
    let seen = Rc::new(RefCell::new(Vec::<PointerEventKind>::new()));
    let seen_cb = Rc::clone(&seen);
    let held: Rc<RefCell<Option<Held>>> = Rc::new(RefCell::new(None));
    let keep = Rc::clone(&held);
    let bitmap = solid_bitmap(200, 100, [255, 0, 0, 255]);
    let mut robot = create_headless_robot_test(500, 400, move || {
        let space = remember(Space::new).with(Clone::clone);
        let visible = rememberMutableStateOf(|| true);
        keep.replace(Some((space.clone(), visible)));
        let seen_inner = Rc::clone(&seen_cb);
        let bitmap_inner = bitmap.clone();
        CompositionLocalProvider([local_space().provides(Some(space))], move || {
            if visible.get() {
                let seen_scope = Rc::clone(&seen_inner);
                SpatialImage(
                    bitmap_inner,
                    SubspaceModifier::new().size(400.0, 200.0),
                    SuperSamplingPattern::None,
                    Sharpening::Normal,
                    move |scope| {
                        let seen_event = Rc::clone(&seen_scope);
                        scope.on_pointer_event(move |event| {
                            seen_event.borrow_mut().push(event.kind);
                        });
                    },
                );
            }
        });
    });
    robot.wait_for_idle();
    let (space, visible) = held.take().expect("composed");
    let panels = space.panels();
    assert_eq!(panels.len(), 1);
    let mut pointers = Pointers::default();
    let picks = PickMeshes::default();
    let aim = |trigger| Aim {
        ray: Ray {
            origin: [0.0, 0.0, 0.0],
            direction: [0.0, 0.0, -1.0],
        },
        pose: Pose::IDENTITY,
        trigger,
        stick: [0.0, 0.0],
        buttons: Default::default(),
        source: crate::InputSource::Controller,
        tip: None,
    };
    let step = |pointers: &mut Pointers, aim: Option<Aim>, ms: u64| {
        pointers.update(
            [None, aim],
            Duration::from_millis(ms),
            (&panels, &picks),
            PointerChoice::default(),
        );
        for gesture in pointers.surface_events() {
            space.deliver_to_surface(gesture);
        }
    };
    step(&mut pointers, Some(aim(0.0)), 16);
    step(&mut pointers, Some(aim(1.0)), 32);
    step(&mut pointers, Some(aim(0.0)), 48);
    step(&mut pointers, None, 64);
    let events = seen.borrow();
    assert!(events.contains(&PointerEventKind::Enter), "{events:?}");
    assert!(events.contains(&PointerEventKind::Down), "{events:?}");
    assert!(events.contains(&PointerEventKind::Up), "{events:?}");
    assert!(events.contains(&PointerEventKind::Exit), "{events:?}");
    drop(events);

    visible.set(false);
    robot.wait_for_idle();
    assert!(images(&space).is_empty());
}

#[test]
fn spatial_image_renders_flat_outside_a_headset() {
    let bitmap = solid_bitmap(64, 64, [0, 255, 0, 255]);
    let mut robot = create_headless_robot_test(200, 200, move || {
        SpatialImage(
            bitmap.clone(),
            SubspaceModifier::new().size(120.0, 80.0),
            SuperSamplingPattern::None,
            Sharpening::Normal,
            |_| {},
        );
    });
    robot.wait_for_idle();
}
