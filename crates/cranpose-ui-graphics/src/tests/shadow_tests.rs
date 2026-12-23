use super::*;

#[test]
fn dp_offset_converts_to_px() {
    let offset = DpOffset::new(Dp(4.0), Dp(-2.5));
    let px = offset.to_px(Density::from_scale(2.0));
    assert_eq!(px, Point::new(8.0, -5.0));
}

#[test]
fn shadow_default_matches_black_src_over() {
    let shadow = Shadow::default();
    assert_eq!(shadow.radius, Dp(0.0));
    assert_eq!(shadow.spread, Dp(0.0));
    assert_eq!(shadow.offset, DpOffset::ZERO);
    assert_eq!(shadow.color, Color::BLACK);
    assert_eq!(shadow.brush, None);
    assert!((shadow.alpha - 1.0).abs() < 1e-6);
    assert_eq!(shadow.blend_mode, BlendMode::SrcOver);
}
