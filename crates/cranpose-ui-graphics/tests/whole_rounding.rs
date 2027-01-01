use cranpose_ui_graphics::whole;

/// Values where rounding goes wrong first: signed zeros, halves either side
/// of zero, the float just below a half, whole numbers near 2^23 and past
/// it, the extremes, infinities and NaN.
fn edge_values() -> Vec<f32> {
    let mut values = vec![
        0.0,
        -0.0,
        0.5,
        -0.5,
        0.499_999_97,
        -0.499_999_97,
        1.5,
        -1.5,
        2.5,
        -2.5,
        1.0 - f32::EPSILON / 2.0,
        -(1.0 - f32::EPSILON / 2.0),
        8_388_607.0,
        8_388_607.5,
        -8_388_607.5,
        8_388_608.0,
        -8_388_608.0,
        16_777_217.0,
        -16_777_217.0,
        2_147_483_520.0,
        2_147_483_648.0,
        -2_147_483_648.0,
        -2_147_483_904.0,
        3.0e9,
        -3.0e9,
        1.0e20,
        -1.0e20,
        f32::MIN_POSITIVE,
        -f32::MIN_POSITIVE,
        f32::MAX,
        f32::MIN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
    ];
    values.extend(values.clone().into_iter().map(f32::next_up));
    values.extend(values.clone().into_iter().map(f32::next_down));
    values
}

/// Every float a thousandth apart across the range layout and pixels use,
/// and one of each 4,093 floats in turn, of every exponent and both signs.
fn sweep() -> impl Iterator<Item = f32> {
    let near = (-2_000_000..=2_000_000).map(|step| step as f32 / 1000.0);
    near.chain((0..=u32::MAX).step_by(4_093).map(f32::from_bits))
}

fn assert_same(name: &str, ours: fn(f32) -> f32, theirs: fn(f32) -> f32) {
    for value in edge_values().into_iter().chain(sweep()) {
        let (ours, theirs) = (ours(value), theirs(value));
        assert!(
            ours.to_bits() == theirs.to_bits() || (ours.is_nan() && theirs.is_nan()),
            "{name}({value:?}) gave {ours:?}, f32::{name} gives {theirs:?}",
        );
    }
}

#[test]
fn floor_matches_f32_floor() {
    assert_same("floor", whole::floor, f32::floor);
}

#[test]
fn ceil_matches_f32_ceil() {
    assert_same("ceil", whole::ceil, f32::ceil);
}

#[test]
fn round_matches_f32_round() {
    assert_same("round", whole::round, f32::round);
}

#[test]
fn round_bounded_matches_f32_round() {
    for value in edge_values()
        .into_iter()
        .chain(sweep())
        .filter(|value| value.abs() < whole::WHOLE_FROM)
    {
        let (ours, theirs) = (whole::round_bounded(value), value.round());
        assert_eq!(
            ours.to_bits(),
            theirs.to_bits(),
            "round_bounded({value:?}) gave {ours:?}, f32::round gives {theirs:?}"
        );
    }
}

#[test]
fn floor_u32_bounded_matches_f32_floor() {
    for value in edge_values()
        .into_iter()
        .chain(sweep())
        .filter(|value| (0.0..=whole::WHOLE_FROM).contains(value))
    {
        let ours = whole::floor_u32_bounded(value);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value is filtered to 0.0..=WHOLE_FROM; lint fires under clippy_budget"
        )]
        let theirs = value.floor() as u32;
        assert_eq!(
            ours, theirs,
            "floor_u32_bounded({value:?}) gave {ours}, f32::floor gives {theirs}"
        );
    }
}

#[test]
fn round_to_i32_matches_to_i32_round() {
    let boundary = [
        4_194_303.0_f32,
        4_194_303.5_f32.next_down(),
        4_194_303.5_f32,
        4_194_304.0_f32.next_down(),
        4_194_304.0_f32,
        4_194_304.5_f32,
        -4_194_303.5_f32,
        -4_194_304.0_f32,
    ];
    for value in edge_values().into_iter().chain(boundary).chain(sweep()) {
        let ours = whole::round_to_i32(value);
        let theirs = whole::to_i32(value.round());
        assert_eq!(
            ours, theirs,
            "round_to_i32({value:?}) gave {ours}, to_i32(f32::round) gives {theirs}"
        );
    }
}

#[test]
fn is_whole_holds_for_the_finite_floats_without_a_fraction() {
    for value in edge_values().into_iter().chain(sweep()) {
        let expected = value.is_finite() && value.fract() == 0.0;
        assert_eq!(whole::is_whole(value), expected, "{value:?}");
    }
}

#[test]
fn floor_size_matches_f64_floor_from_zero_to_2_52() {
    let edges = [
        0.0,
        0.5_f64.next_down(),
        0.5,
        1.0_f64.next_down(),
        1.0,
        1.0_f64.next_up(),
        4_503_599_627_370_494.5,
        4_503_599_627_370_495.5,
        4_503_599_627_370_496.0,
        f64::MIN_POSITIVE,
        f64::from_bits(1),
    ];
    let last = 4_503_599_627_370_496.0_f64.to_bits();
    let step = usize::try_from(last / 3_000_017).expect("a stride fits in usize");
    for value in edges
        .into_iter()
        .chain((0..=last).step_by(step).map(f64::from_bits))
    {
        let (ours, theirs) = (whole::floor_size(value), value.floor());
        assert_eq!(
            ours.to_bits(),
            theirs.to_bits(),
            "{value:e}: {ours} against {theirs}"
        );
    }
}
