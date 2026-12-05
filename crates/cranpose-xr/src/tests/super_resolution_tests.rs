use super::*;

fn bilinear_step_1d(x: f32, left: [f32; 3], right: [f32; 3]) -> [f32; 3] {
    // 1D step edge between texel center 1.5 (`left`) and texel center 2.5 (`right`).
    let t = (x - 1.5).clamp(0.0, 1.0);
    [
        left[0] + (right[0] - left[0]) * t,
        left[1] + (right[1] - left[1]) * t,
        left[2] + (right[2] - left[2]) * t,
    ]
}

fn sample_vertical_edge(x: f32, left: [f32; 3], right: [f32; 3], sharpness: f32) -> [f32; 3] {
    let e = bilinear_step_1d(x, left, right);
    let d = bilinear_step_1d(x - 1.0, left, right);
    let f = bilinear_step_1d(x + 1.0, left, right);
    sharpen_pixel(e, [e, d, f, e], sharpness)
}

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
fn flat_and_zero_sharpness_regions_pass_through_unchanged() {
    let flat = [0.42, 0.51, 0.63];
    assert_eq!(sharpen_pixel(flat, [flat; 4], 1.5), flat);

    // Sub-threshold noise below the compression floor is not amplified.
    let quiet = [0.42 + 2.0 / 255.0, 0.51, 0.63];
    assert_eq!(sharpen_pixel(flat, [quiet, flat, flat, quiet], 2.0), flat);

    // Zero sharpness is exact bilinear passthrough even on a sharp edge.
    let edge_sample = sample_vertical_edge(2.25, [0.0; 3], [0.9; 3], 0.0);
    assert_eq!(edge_sample, bilinear_step_1d(2.25, [0.0; 3], [0.9; 3]));
}

#[test]
fn edge_sweep_across_texel_boundaries_is_monotonic_continuous_and_ring_free() {
    let dark = [0.0, 0.0, 0.0];
    let bright = [0.9, 0.9, 0.9];

    for sharpness in [0.5, DEFAULT_SHARPNESS, 1.0, 2.0] {
        let mut prev = 0.0f32;
        for step in 0..=80 {
            let x = 0.5 + step as f32 * 0.05;
            let out = sample_vertical_edge(x, dark, bright, sharpness)[0];
            assert!(
                out >= dark[0] && out <= bright[0],
                "overshoot at x={x} sharpness={sharpness}: {out}"
            );
            assert!(
                out + 1e-6 >= prev,
                "non-monotonic jump (pixelation staircasing) at x={x} sharpness={sharpness}: prev={prev} out={out}"
            );
            assert!(
                out - prev < 0.12,
                "discontinuous jump across texel boundary at x={x} sharpness={sharpness}: prev={prev} out={out}"
            );
            prev = out;
        }
        // Bright side tightens upward and dark side tightens downward while midpoint stays centered.
        let base_hi = bilinear_step_1d(2.25, dark, bright)[0];
        let sharp_hi = sample_vertical_edge(2.25, dark, bright, sharpness)[0];
        let base_lo = bilinear_step_1d(1.75, dark, bright)[0];
        let sharp_lo = sample_vertical_edge(1.75, dark, bright, sharpness)[0];
        let mid = sample_vertical_edge(2.0, dark, bright, sharpness)[0];
        assert!(
            sharp_hi > base_hi,
            "expected upper edge tightening at sharpness={sharpness}"
        );
        assert!(
            sharp_lo < base_lo,
            "expected lower edge tightening at sharpness={sharpness}"
        );
        assert!((mid - 0.45).abs() < 1e-5, "edge midpoint shifted: {mid}");
    }
}

#[test]
fn equal_luminance_chroma_edges_sharpen_without_clipping() {
    // Red and blue share identical luminance (0.25*r + 0.5*g + 0.25*b = 0.20) yet form a crisp color edge.
    let red = [0.8, 0.0, 0.0];
    let blue = [0.0, 0.0, 0.8];
    let base = bilinear_step_1d(2.25, red, blue);
    let sharp = sample_vertical_edge(2.25, red, blue, 1.0);
    assert!(
        sharp[2] > base[2],
        "blue channel should tighten toward blue side: {sharp:?}"
    );
    assert!(
        sharp[0] < base[0],
        "red channel should tighten away from blue side: {sharp:?}"
    );
    assert_eq!(sharp[1], 0.0);
}
