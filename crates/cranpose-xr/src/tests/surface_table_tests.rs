use std::cell::Cell;

use super::*;
use crate::{
    Pose, Sharpening, StereoMode, SuperSamplingPattern,
    space::{Mobility, Ride, Shape},
    stereo_mode::{Eye, EyeView},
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
    }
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
    table.sync(&panels, 1.5, |_id, _size| {
        let next = created.get() + 1;
        created.set(next);
        Some((next, surface_key))
    });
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
    table.sync(&[owner], 1.5, |_, _| {
        panic!("owner swapchain must stay alive without recreation");
    });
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

    table.sync(&[owner, view, unknown], 1.5, |_, _| Some((7, surface_key)));
    assert_eq!(table.resolve(&view).map(|(sc, ..)| *sc), Some(7));
    assert!(table.resolve(&unknown).is_none());

    // Once the owner leaves, its swapchain drops even while the borrowed view remains in `panels`.
    table.sync(&[view], 1.5, |_, _| {
        panic!("borrowed view must never create a swapchain");
    });
    assert!(
        table.resolve(&view).is_none(),
        "view whose owner left must draw nothing"
    );
    assert!(table.resolve(&owner).is_none());
}
