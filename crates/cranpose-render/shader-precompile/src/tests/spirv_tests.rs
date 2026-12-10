use super::*;

fn temp_ndk_dir(label: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("unix clock")
        .as_nanos();
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../target/test-output/spirv-opt")
        .join(format!(
            "cranpose_spirv_opt_{label}_{}_{stamp}",
            std::process::id()
        ));
    drop(fs::remove_dir_all(&dir));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn touch_file(path: &Path) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::write(path, b"").expect("write dummy tool");
}

#[test]
fn resolve_spirv_opt_falls_back_through_ndk_roots_and_host_tags() {
    let root = temp_ndk_dir("fallback");
    let explicit = root.join("custom/spirv-opt");
    let home = root.join("ndk-home");
    let fallback = root.join("ndk-root");
    let home_x64 = home.join("shader-tools/darwin-x86_64/spirv-opt");
    let home_arm64 = home.join("shader-tools/darwin-aarch64/spirv-opt");
    let root_x64 = fallback.join("shader-tools/linux-x86_64/spirv-opt");
    let win_x64 = fallback.join("shader-tools/windows-x86_64/spirv-opt.exe");
    touch_file(&explicit);
    touch_file(&home_x64);
    touch_file(&root_x64);
    touch_file(&win_x64);

    let home_str = home.to_str().expect("utf8 path");
    let root_str = fallback.to_str().expect("utf8 path");
    let explicit_str = explicit.to_str().expect("utf8 path");

    assert_eq!(
        resolve_spirv_opt(
            Some(explicit_str),
            &[Some(home_str)],
            "macos",
            "aarch64",
            |_| true
        ),
        Some(explicit)
    );
    assert_eq!(
        resolve_spirv_opt(None, &[Some(home_str)], "macos", "aarch64", |_| true),
        Some(PathBuf::from("spirv-opt"))
    );
    assert_eq!(
        resolve_spirv_opt(
            None,
            &[Some(home_str), Some(root_str)],
            "macos",
            "aarch64",
            |p| { p == home_x64 }
        ),
        Some(home_x64.clone())
    );
    // Skips a present NDK file that cannot run on the host instead of labeling raw output safeopt.
    assert_eq!(
        resolve_spirv_opt(
            None,
            &[Some(home_str), Some(root_str)],
            "macos",
            "aarch64",
            |_| false
        ),
        None
    );
    touch_file(&home_arm64);
    assert_eq!(
        resolve_spirv_opt(None, &[Some(home_str)], "macos", "aarch64", |p| {
            p == home_arm64 || p == home_x64
        }),
        Some(home_arm64)
    );
    assert_eq!(
        resolve_spirv_opt(
            None,
            &[Some(home_str), Some(root_str)],
            "linux",
            "x86_64",
            |p| { p == root_x64 }
        ),
        Some(root_x64)
    );
    assert_eq!(
        resolve_spirv_opt(None, &[Some(root_str)], "windows", "x86_64", |p| p
            == win_x64),
        Some(win_x64)
    );

    drop(fs::remove_dir_all(&root));
}
