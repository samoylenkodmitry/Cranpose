use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use super::*;
use crate::{
    Pose, Sharpening, StereoMode, SuperSamplingPattern,
    space::{Mobility, Ride, Shape},
    stereo_mode::{Eye, EyeView},
};

const QUEST_SPEC: SurfaceSpec = SurfaceSpec {
    density: 1.5,
    max_size: (8192, 8192),
};

fn slot(
    id: u64,
    size: [f32; 2],
    source_rect: Option<[f32; 4]>,
    origin: SurfaceOrigin,
) -> PanelSlot {
    PanelSlot {
        id,
        kind: PanelKind::Surface(SurfacePicture {
            stereo_mode: StereoMode::Mono,
            sampling: SuperSamplingPattern::None,
            sharpening: Sharpening::Normal,
            source_rect,
            origin,
        }),
        atlas: [0.0, 0.0, size[0], size[1]],
        pose: Pose::IDENTITY,
        mobility: Mobility::Fixed,
        shape: Shape::Flat,
        priority: 0,
        resize: None,
        room: size,
        ride: Ride::Free,
        tracked: None,
        pointer_reach: crate::space::PointerReach::Interactive,
    }
}

#[derive(Clone)]
struct FakeSwapchain {
    id: u32,
    producer: Rc<Cell<Option<[u32; 2]>>>,
}

#[test]
fn borrowed_view_shares_owner_swapchain_with_its_own_crop_and_leaves_without_dropping_owner() {
    let mut table: SurfaceTable<u32> = SurfaceTable::new();
    let created = Cell::new(0u32);
    let surface_key = SurfaceKey(0x1234);

    let owner = slot(1, [1600.0, 900.0], None, SurfaceOrigin::Own);
    let view = slot(
        2,
        [500.0, 280.0],
        Some([0.25, 0.25, 0.75, 0.75]),
        SurfaceOrigin::Shared(surface_key),
    );
    let panels = [owner, view];
    table.sync(
        &panels,
        QUEST_SPEC,
        |_id, _size| {
            let next = created.get() + 1;
            created.set(next);
            Some((next, surface_key))
        },
        |_, _| false,
        |_| None,
    );
    assert_eq!(created.get(), 1, "shared view must create no new swapchain");

    let (owner_sc, owner_size, owner_pic) = table.resolve(&owner).expect("owner resolves");
    let (view_sc, view_size, view_pic) = table.resolve(&view).expect("view resolves");
    assert_eq!(
        *owner_sc, *view_sc,
        "view must borrow the owner's swapchain"
    );
    assert_eq!(owner_size, (2400, 1350));
    assert_eq!(view_size, (2400, 1350));

    let owner_views: Vec<EyeView> = owner_pic
        .stereo_mode
        .views(owner_size, owner_pic.source_rect)
        .collect();
    let view_views: Vec<EyeView> = view_pic
        .stereo_mode
        .views(view_size, view_pic.source_rect)
        .collect();
    assert_eq!(
        owner_views,
        vec![EyeView {
            eye: Eye::Both,
            offset: [0, 0],
            extent: [2400, 1350],
        }]
    );
    assert_eq!(
        view_views,
        vec![EyeView {
            eye: Eye::Both,
            offset: [600, 338],
            extent: [1200, 675],
        }]
    );

    // Removing the borrowed view leaves the owner's swapchain intact.
    table.sync(
        &[owner],
        QUEST_SPEC,
        |_, _| panic!("owner swapchain must stay alive without recreation"),
        |_, _| false,
        |_| None,
    );
    assert_eq!(table.resolve(&owner).map(|(sc, ..)| *sc), Some(1));
}

#[test]
fn borrowed_view_draws_nothing_once_owner_leaves_and_never_keeps_swapchain_alive() {
    let mut table: SurfaceTable<u32> = SurfaceTable::new();
    let surface_key = SurfaceKey(0xABCD);

    let owner = slot(10, [1600.0, 900.0], None, SurfaceOrigin::Own);
    let view = slot(
        11,
        [400.0, 225.0],
        Some([0.0, 0.0, 0.5, 0.5]),
        SurfaceOrigin::Shared(surface_key),
    );
    let unknown = slot(
        12,
        [400.0, 225.0],
        None,
        SurfaceOrigin::Shared(SurfaceKey(0xDEAD)),
    );

    table.sync(
        &[owner, view, unknown],
        QUEST_SPEC,
        |_, _| Some((7, surface_key)),
        |_, _| false,
        |_| None,
    );
    assert_eq!(table.resolve(&view).map(|(sc, ..)| *sc), Some(7));
    assert!(table.resolve(&unknown).is_none());

    // Once the owner leaves, its swapchain drops even while the borrowed view remains in `panels`.
    table.sync(
        &[view],
        QUEST_SPEC,
        |_, _| panic!("borrowed view must never create a swapchain"),
        |_, _| false,
        |_| None,
    );
    assert!(
        table.resolve(&view).is_none(),
        "view whose owner left must draw nothing"
    );
    assert!(table.resolve(&owner).is_none());
}

#[test]
fn panels_above_runtime_max_clamp_preserving_aspect_ratio() {
    let mut table: SurfaceTable<u32> = SurfaceTable::new();
    let created_sizes = RefCell::new(Vec::new());

    // 6.0 m and 8.0 m panels both exceed Quest 3's 8192 pixel ceiling at 1.5 px/dp (9000 and 12000).
    let six_meter = slot(1, [6000.0, 3375.0], None, SurfaceOrigin::Own);
    let eight_meter = slot(2, [8000.0, 4500.0], None, SurfaceOrigin::Own);
    let tall = slot(3, [3375.0, 6000.0], None, SurfaceOrigin::Own);
    let non_finite = slot(4, [f32::NAN, f32::INFINITY], None, SurfaceOrigin::Own);
    let panels = [six_meter, eight_meter, tall, non_finite];

    let fake_surface = |id: u64| {
        (
            u32::try_from(id).expect("test panel id fits u32"),
            SurfaceKey(usize::try_from(id).expect("test panel id fits usize")),
        )
    };

    table.sync(
        &panels,
        QUEST_SPEC,
        |id, size| {
            created_sizes.borrow_mut().push((id, size));
            Some(fake_surface(id))
        },
        |_, _| false,
        |_| None,
    );

    assert_eq!(
        *created_sizes.borrow(),
        vec![
            (1, (8192, 4608)),
            (2, (8192, 4608)),
            (3, (4608, 8192)),
            (4, (1, 1)),
        ]
    );
    assert_eq!(
        table.resolve(&six_meter).map(|(_, size, _)| size),
        Some((8192, 4608))
    );

    // On a 4096-capped runtime, a 3.0 m panel (4500 x 2532) and extreme aspect ratios stay valid.
    let mut capped: SurfaceTable<u32> = SurfaceTable::new();
    let capped_sizes = RefCell::new(Vec::new());
    let three_meter = slot(10, [3000.0, 1688.0], None, SurfaceOrigin::Own);
    let strip = slot(11, [20000.0, 1.0], None, SurfaceOrigin::Own);
    capped.sync(
        &[three_meter, strip],
        SurfaceSpec {
            density: 1.5,
            max_size: (4096, 4096),
        },
        |id, size| {
            capped_sizes.borrow_mut().push((id, size));
            Some(fake_surface(id))
        },
        |_, _| false,
        |_| None,
    );
    assert_eq!(
        *capped_sizes.borrow(),
        vec![(10, (4096, 2305)), (11, (4096, 1))]
    );

    // An unreported (0, 0) runtime ceiling leaves valid sizes unchanged.
    let mut unreported: SurfaceTable<u32> = SurfaceTable::new();
    let normal = slot(20, [1600.0, 900.0], None, SurfaceOrigin::Own);
    unreported.sync(
        &[normal],
        SurfaceSpec {
            density: 1.5,
            max_size: (0, 0),
        },
        |id, _| Some(fake_surface(id)),
        |_, _| false,
        |_| None,
    );
    assert_eq!(
        unreported.resolve(&normal).map(|(_, size, _)| size),
        Some((2400, 1350))
    );
}

#[test]
fn producer_buffer_size_updates_declared_size_in_place_and_refines_crops() {
    let mut table: SurfaceTable<FakeSwapchain> = SurfaceTable::new();
    let created = Cell::new(0u32);
    let updates = RefCell::new(Vec::new());
    let producer = Rc::new(Cell::new(None::<[u32; 2]>));
    let surface_key = SurfaceKey(0x2222);

    // Hand-sized 42 cm panel starts at 630 x 354 declared pixels.
    let owner = slot(1, [420.0, 236.0], None, SurfaceOrigin::Own);
    let view = slot(
        2,
        [480.0, 270.0],
        Some([0.4, 0.4, 0.6, 0.6]),
        SurfaceOrigin::Shared(surface_key),
    );
    let panels = [owner, view];

    let sync_once = |table: &mut SurfaceTable<FakeSwapchain>| {
        let producer = Rc::clone(&producer);
        table.sync(
            &panels,
            QUEST_SPEC,
            |_id, _size| {
                let next = created.get() + 1;
                created.set(next);
                Some((
                    FakeSwapchain {
                        id: next,
                        producer: Rc::clone(&producer),
                    },
                    surface_key,
                ))
            },
            |sc, size| {
                updates.borrow_mut().push((sc.id, size));
                true
            },
            |sc| sc.producer.get(),
        );
    };

    sync_once(&mut table);
    assert_eq!(created.get(), 1);
    assert!(updates.borrow().is_empty());
    assert_eq!(
        table.resolve(&owner).map(|(_, size, _)| size),
        Some((630, 354))
    );

    // Producer starts decoding at 3840 x 2160: declared size updates in place once, and both owner
    // and borrowed view compute imageRect in exact producer pixels.
    producer.set(Some([3840, 2160]));
    sync_once(&mut table);
    sync_once(&mut table);
    assert_eq!(created.get(), 1, "swapchain must update in place");
    assert_eq!(*updates.borrow(), vec![(1, (3840, 2160))]);

    let (_, view_size, view_pic) = table.resolve(&view).expect("view resolves");
    assert_eq!(view_size, (3840, 2160));
    let view_crops: Vec<EyeView> = view_pic
        .stereo_mode
        .views(view_size, view_pic.source_rect)
        .collect();
    assert_eq!(
        view_crops,
        vec![EyeView {
            eye: Eye::Both,
            offset: [1536, 864],
            extent: [768, 432],
        }]
    );

    // Mid-stream resolution switch updates in place again.
    producer.set(Some([2560, 1440]));
    sync_once(&mut table);
    assert_eq!(
        table.resolve(&owner).map(|(_, size, _)| size),
        Some((2560, 1440))
    );

    // Oversized producer size clamps to the runtime ceiling, and zero dimensions are ignored.
    producer.set(Some([10000, 5625]));
    sync_once(&mut table);
    assert_eq!(
        table.resolve(&owner).map(|(_, size, _)| size),
        Some((8192, 4608))
    );
    producer.set(Some([0, 2160]));
    sync_once(&mut table);
    assert_eq!(
        table.resolve(&owner).map(|(_, size, _)| size),
        Some((8192, 4608))
    );
    assert_eq!(
        *updates.borrow(),
        vec![(1, (3840, 2160)), (1, (2560, 1440)), (1, (8192, 4608))]
    );
}

#[test]
fn unsupported_or_failing_update_keeps_declared_size_without_retrying_same_size() {
    let mut table: SurfaceTable<FakeSwapchain> = SurfaceTable::new();
    let producer = Rc::new(Cell::new(None::<[u32; 2]>));
    let attempts = RefCell::new(Vec::new());
    let surface_key = SurfaceKey(0x3333);
    let owner = slot(1, [420.0, 236.0], None, SurfaceOrigin::Own);
    let panels = [owner];

    let sync_once = |table: &mut SurfaceTable<FakeSwapchain>| {
        let producer = Rc::clone(&producer);
        table.sync(
            &panels,
            QUEST_SPEC,
            |_id, _size| {
                Some((
                    FakeSwapchain {
                        id: 1,
                        producer: Rc::clone(&producer),
                    },
                    surface_key,
                ))
            },
            |_sc, size| {
                attempts.borrow_mut().push(size);
                false
            },
            |sc| sc.producer.get(),
        );
    };

    sync_once(&mut table);
    producer.set(Some([3840, 2160]));
    sync_once(&mut table);
    sync_once(&mut table);
    sync_once(&mut table);

    // Runtime rejected or lacked the extension: declared size stays at 630 x 354 so imageRect
    // never exceeds runtime swapchain bounds, and the same size is not retried every frame.
    assert_eq!(
        table.resolve(&owner).map(|(_, size, _)| size),
        Some((630, 354))
    );
    assert_eq!(*attempts.borrow(), vec![(3840, 2160)]);
}
