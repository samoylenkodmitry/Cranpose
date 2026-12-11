const SAMPLE_WGSL: &str = cranpose_macros::include_wgsl!("sample_inventory.wgsl");

#[test]
fn include_wgsl_strips_comments_in_const_item() {
    assert_eq!(
        SAMPLE_WGSL, "\nfn answer() -> f32 {\nreturn 42.0;\n}\n",
        "include_wgsl! must preserve stripped lines verbatim"
    );
}
