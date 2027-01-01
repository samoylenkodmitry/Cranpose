use super::font_scale;

#[test]
fn a_larger_root_font_reads_as_a_scale_and_no_size_reads_as_one() {
    assert_eq!(font_scale(Some(16.0)), 1.0);
    assert_eq!(font_scale(Some(20.0)), 1.25);
    assert_eq!(font_scale(Some(24.0)), 1.5);
    assert_eq!(font_scale(None), 1.0);
    assert_eq!(font_scale(Some(0.0)), 1.0);
}
