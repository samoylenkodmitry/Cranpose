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

#[test]
fn resolve_spirv_opt_discovers_vulkan_sdk_and_newest_android_sdk_ndk() {
    let root = temp_ndk_dir("sdks");
    let vulkan = root.join("vulkan");
    let vulkan_bin = vulkan.join("bin/spirv-opt");
    let sdk = root.join("android-sdk");
    let ndk_old = sdk.join("ndk/26.1.10909125/shader-tools/darwin-x86_64/spirv-opt");
    let ndk_new = sdk.join("ndk/30.0.16248370/shader-tools/darwin-x86_64/spirv-opt");
    touch_file(&vulkan_bin);
    touch_file(&ndk_old);
    touch_file(&ndk_new);

    let vulkan_str = vulkan.to_str().expect("utf8 path");
    let sdk_str = sdk.to_str().expect("utf8 path");

    assert_eq!(
        resolve_spirv_opt_with_sdks(
            None,
            &[],
            Some(vulkan_str),
            &[Some(sdk_str)],
            "macos",
            "aarch64",
            |p| p == vulkan_bin || p == ndk_new
        ),
        Some(vulkan_bin)
    );
    assert_eq!(
        resolve_spirv_opt_with_sdks(None, &[], None, &[Some(sdk_str)], "macos", "aarch64", |p| p
            == ndk_old
            || p == ndk_new),
        Some(ndk_new)
    );

    drop(fs::remove_dir_all(&root));
}

#[test]
fn spirv_opt_policy_fails_release_without_the_tool_unless_opted_out() {
    let policy = |profile, allow_unoptimized, tool_found| {
        evaluate_spirv_opt_policy(SpirvOptPolicyInputs {
            profile: Some(profile),
            allow_unoptimized,
            tool_found,
        })
    };
    assert_eq!(policy("release", false, true), SpirvOptPolicy::Available);
    assert_eq!(policy("release", false, false), SpirvOptPolicy::Fail);
    assert_eq!(policy("release", true, false), SpirvOptPolicy::Warn);
    assert_eq!(policy("debug", false, false), SpirvOptPolicy::Warn);
}

#[test]
fn spirv_opt_none_skips_the_tool_found_on_path() {
    let runs_everywhere = |_: &Path| true;
    assert_eq!(
        resolve_spirv_opt_with_sdks(None, &[], None, &[], "linux", "x86_64", runs_everywhere),
        Some(PathBuf::from("spirv-opt"))
    );
    assert_eq!(
        resolve_spirv_opt_with_sdks(
            Some(SPIRV_OPT_NONE),
            &[],
            None,
            &[],
            "linux",
            "x86_64",
            runs_everywhere
        ),
        None
    );
}
