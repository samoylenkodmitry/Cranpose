use super::{ATLAS_SIZE_STEP, AtlasPacker, atlas_limit, padded_dimension};

#[test]
fn atlas_limit_chooses_power_of_two_from_texture_and_both_viewport_dims() {
    assert_eq!(atlas_limit(8192, None), 4096);
    assert_eq!(atlas_limit(4096, Some([2048, 4096])), 2048);
    assert_eq!(atlas_limit(4096, Some([4096, 2048])), 2048);
    assert_eq!(atlas_limit(4096, Some([3000, 2500])), 2048);
    assert_eq!(atlas_limit(2048, Some([4096, 4096])), 2048);
}

#[test]
fn padded_dimensions_step_by_an_eighth_of_their_magnitude_and_never_exceed_the_limit() {
    assert_eq!(padded_dimension(1, 4096), ATLAS_SIZE_STEP);
    assert_eq!(padded_dimension(17, 4096), 32);
    assert_eq!(padded_dimension(300, 4096), 320);
    assert_eq!(padded_dimension(1080, 4096), 1280);
    assert_eq!(padded_dimension(2072, 4096), 2560);
    assert_eq!(padded_dimension(4000, 4096), 4096);
    assert_eq!(padded_dimension(2100, 3000), 2560);
    assert_eq!(padded_dimension(2900, 3000), 3000);
    assert_eq!(padded_dimension(24, 20), 20);
}

#[test]
fn a_packer_with_a_shelf_width_opens_shelves_below_instead_of_widening() {
    let mut packer = AtlasPacker::new(4096).with_shelf_width(100);
    let placed: Vec<(u32, u32)> = (0..4)
        .filter_map(|_| packer.place(40, 30))
        .map(|placement| (placement.x, placement.y))
        .collect();
    assert_eq!(placed, vec![(0, 0), (40, 0), (0, 30), (40, 30)]);
    let wide = packer
        .place(300, 10)
        .expect("wider than a shelf still fits");
    assert_eq!((wide.x, wide.y), (0, 60), "it opens a shelf of its own");
    assert_eq!(packer.atlases().len(), 1);
    assert_eq!(
        (packer.atlases()[0].width, packer.atlases()[0].height),
        (300, 70)
    );
    assert!(
        packer.place(100, 4050).is_some(),
        "overflow item fits in a second atlas"
    );
    assert_eq!(
        packer.atlases().len(),
        2,
        "overflow item opens a second atlas"
    );
    packer.reset(4096, 100);
    assert!(packer.atlases().is_empty(), "reset clears active atlases");
    let reused = packer
        .place(50, 20)
        .expect("smaller batch fits in first atlas after reset");
    assert_eq!(
        (reused.atlas, reused.x, reused.y),
        (0, 0, 0),
        "first placement after reset starts at origin of atlas 0"
    );
    assert_eq!(
        packer.atlases().len(),
        1,
        "reset hides earlier overflow atlases from active output"
    );
    assert_eq!(
        (packer.atlases()[0].width, packer.atlases()[0].height),
        (50, 20),
        "reused atlas resets its tracked extent"
    );
    assert_eq!(
        AtlasPacker::new(64).with_shelf_width(1000).shelf_width,
        64,
        "a shelf never runs past the limit"
    );
}
