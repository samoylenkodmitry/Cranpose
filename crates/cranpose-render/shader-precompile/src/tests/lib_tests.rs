use super::*;

#[test]
fn web_wgsl_auto_mode_folds_specialized_variants_without_duplicating_plain_shaders() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("unix clock")
        .as_nanos();
    let workspace_target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../target");
    let base = if workspace_target.is_dir() {
        workspace_target.join("test-output")
    } else {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/test-output")
    };
    let dir = base.join(format!(
        "cranpose_web_auto_wgsl_{}_{stamp}",
        std::process::id()
    ));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(&dir).expect("create temp dir");

    let mut bundle = RuntimeShaderBundle::new("mixed_web");
    bundle.add("plain_glass", cranpose_ui_graphics::LIQUID_GLASS_WGSL);
    let mut glass =
        cranpose_ui_graphics::RuntimeShader::new(cranpose_ui_graphics::LIQUID_GLASS_WGSL);
    cranpose_ui_graphics::specialize_liquid_glass_with_folds(&mut glass, true);
    bundle.add_specialized(
        "folded_glass",
        cranpose_ui_graphics::LIQUID_GLASS_WGSL,
        glass.overrides(),
    );
    let analyzed = bundle.analyze_all().expect("analyze mixed bundle");
    let variants = compile_in_memory_web_wgsl(
        "mixed_web",
        &dir,
        &analyzed,
        wgsl::WebWgslSelection::SpecializedOnly,
    )
    .expect("auto web wgsl compile");
    assert!(
        variants[0].3.wgsl.is_none(),
        "zero-override shader must not duplicate raw WGSL under Auto"
    );
    let folded = variants[1]
        .3
        .wgsl
        .as_deref()
        .expect("the specialized glass must emit folded WGSL");
    assert!(folded.len() < cranpose_ui_graphics::LIQUID_GLASS_WGSL.len());

    drop(fs::remove_dir_all(&dir));
}
