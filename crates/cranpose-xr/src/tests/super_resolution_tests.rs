use super::*;

#[test]
fn validation_rejects_zero_dimensions_and_out_of_range_sharpness() {
    assert!(SuperResolution::new((2064, 2208)).checked().is_ok());
    assert!(
        SuperResolution::new((2064, 2208))
            .with_sharpness(0.0)
            .checked()
            .is_ok()
    );
    assert!(
        SuperResolution::new((2064, 2208))
            .with_sharpness(2.0)
            .checked()
            .is_ok()
    );
    assert!(SuperResolution::new((0, 2208)).checked().is_err());
    assert!(SuperResolution::new((2064, 0)).checked().is_err());
    assert!(
        SuperResolution::new((2064, 2208))
            .with_sharpness(-0.1)
            .checked()
            .is_err()
    );
    assert!(
        SuperResolution::new((2064, 2208))
            .with_sharpness(2.5)
            .checked()
            .is_err()
    );
    assert!(
        SuperResolution::new((2064, 2208))
            .with_sharpness(f32::NAN)
            .checked()
            .is_err()
    );
}

#[test]
fn fast_lanczos2_hits_exact_zero_crossings_and_negative_sharpening_lobe() {
    assert!((fast_lanczos2(0.0) - 64.0).abs() < 1e-5);
    assert!(fast_lanczos2(1.0).abs() < 1e-5);
    assert!(fast_lanczos2(2.0) < 0.0);
    assert!(fast_lanczos2(4.0).abs() < 1e-5);
}

#[test]
fn flat_regions_pass_through_unchanged_without_noise_amplification() {
    let flat = [0.42, 0.51, 0.63];
    let out = reconstruct_pixel(flat, [flat; 4], [0.25, -0.15], 1.5);
    assert_eq!(out, flat);
}

#[test]
fn high_contrast_edges_sharpen_monotonically_without_ringing() {
    // Bright-side sample next to a vertical dark-to-bright step edge.
    let dark = [0.1, 0.1, 0.1];
    let bright = [0.9, 0.9, 0.9];
    let center = [0.65, 0.65, 0.65];
    let neighbors = [dark, bright, dark, bright];

    let soft = reconstruct_pixel(center, neighbors, [0.2, 0.0], 0.0);
    let sharp = reconstruct_pixel(center, neighbors, [0.2, 0.0], 1.0);
    assert!(
        sharp[0] > soft[0],
        "higher sharpness should increase edge contrast: soft={soft:?} sharp={sharp:?}"
    );
    assert!(
        sharp[0] <= bright[0] && sharp[0] >= dark[0],
        "anti-ringing clamp must keep edge inside neighbor bounds: {sharp:?}"
    );
}
