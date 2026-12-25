// A build goes on without the optional tools of the system and tells what the
// app loses. Each test runs a build script's part in a process of its own,
// whose tools are the ones on its PATH.

use std::path::{Path, PathBuf};

use cranpose_shader_precompile::{PrecompileTarget, RuntimeShaderBundle};
use cranpose_ui_graphics::RUNTIME_SHADER_PRELUDE_WGSL;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("system_tools_{tag}_{}", std::process::id()));
    drop(std::fs::remove_dir_all(&dir));
    std::fs::create_dir_all(&dir).expect("create a temporary folder");
    dir
}

// A bundle of one shader for the target that the environment names.
fn bundle() -> RuntimeShaderBundle {
    let mut bundle = RuntimeShaderBundle::new("system_tools");
    bundle.add(
        "first",
        format!(
            "{RUNTIME_SHADER_PRELUDE_WGSL}\n\
             @fragment fn effect_fs(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
                 return vec4<f32>(input.uv.x, input.uv.y, u[0].x, 1.0);\n\
             }}\n"
        ),
    );
    bundle
}

// What `case` prints as a build script for `target_os` whose tools are the ones in `tools`.
fn build_with(
    case: &str,
    target_os: &str,
    tools: &Path,
    environment: &[(&str, &str)],
) -> Vec<String> {
    let mut command =
        std::process::Command::new(std::env::current_exe().expect("this test's program"));
    command
        .args(["--exact", case, "--ignored", "--nocapture"])
        .env("PATH", tools)
        .env("HOME", tools)
        .env("LOCALAPPDATA", tools)
        .env("PROFILE", "release")
        .env("OUT_DIR", tools.join("out"))
        .env("CARGO_CFG_TARGET_OS", target_os)
        .env("CARGO_CFG_TARGET_ENV", "")
        .env("CARGO_CFG_TARGET_ARCH", "aarch64");
    for tool in [
        "SPIRV_OPT",
        "VULKAN_SDK",
        "ANDROID_HOME",
        "ANDROID_SDK_ROOT",
        "ANDROID_NDK",
        "ANDROID_NDK_HOME",
        "ANDROID_NDK_ROOT",
    ] {
        command.env_remove(tool);
    }
    let output = command
        .envs(environment.iter().copied())
        .output()
        .expect("run the build script's part");
    let printed = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        output.status.success(),
        "{printed}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    printed.lines().map(ToOwned::to_owned).collect()
}

fn warnings(printed: &[String]) -> Vec<&str> {
    printed
        .iter()
        .filter_map(|line| line.strip_prefix("cargo::warning="))
        .collect()
}

#[test]
fn a_release_build_goes_on_without_spirv_opt() {
    let tools = temp_dir("no_spirv_opt");
    let printed = build_with("builds_for_vulkan", "linux", &tools, &[]);
    let told = warnings(&printed);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("spirv-tools"), "{told:?}");

    let printed = build_with(
        "builds_for_vulkan",
        "linux",
        &tools,
        &[("SPIRV_OPT", "none")],
    );
    assert_eq!(warnings(&printed), Vec::<&str>::new());
    drop(std::fs::remove_dir_all(&tools));
}

#[test]
#[ignore = "run by a_release_build_goes_on_without_spirv_opt"]
fn builds_for_vulkan() {
    for _ in 0..2 {
        let report = bundle().build().expect("a build without spirv-opt");
        assert_eq!(report.target, PrecompileTarget::VulkanSpirV);
    }
}

#[test]
fn an_apple_build_goes_on_without_xcode() {
    let tools = temp_dir("no_xcode");
    let printed = build_with("builds_without_the_metal_compiler", "ios", &tools, &[]);
    let told = warnings(&printed);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("MetalToolchain"), "{told:?}");
    drop(std::fs::remove_dir_all(&tools));
}

#[test]
#[ignore = "run by the tests of a missing Metal compiler"]
fn builds_without_the_metal_compiler() {
    let report = bundle().build().expect("a build without the compiler");
    assert_eq!(report.target, PrecompileTarget::WgslOnly);

    // Who asks for a Metal library learns that there is none.
    let error = bundle()
        .with_target(PrecompileTarget::MacOsMetal)
        .build()
        .expect_err("a Metal library without the compiler");
    assert!(error.contains("Apple Metal toolchain"), "{error}");
}

#[cfg(unix)]
mod xcode {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    // The tools of an Xcode whose `xcrun` runs `script` first.
    fn tools_with_xcrun(tag: &str, script: &str) -> PathBuf {
        let tools = temp_dir(tag);
        let xcrun = tools.join("xcrun");
        std::fs::write(
            &xcrun,
            format!("#!/bin/sh\n{script}\nexec /usr/bin/xcrun \"$@\"\n"),
        )
        .expect("write xcrun");
        std::fs::set_permissions(&xcrun, std::fs::Permissions::from_mode(0o755))
            .expect("make xcrun run");
        tools
    }

    // Xcode 26 without its download finds a `metal` that does not compile.
    #[test]
    fn an_apple_build_goes_on_without_the_metal_toolchain() {
        let tools = tools_with_xcrun(
            "no_metal_toolchain",
            r#"case " $* " in
  *" --find "*) echo /found; exit 0 ;;
  *) echo "error: cannot execute tool 'metal' due to missing Metal Toolchain" >&2; exit 1 ;;
esac"#,
        );
        let printed = build_with("builds_without_the_metal_compiler", "macos", &tools, &[]);
        assert_eq!(warnings(&printed).len(), 1, "{printed:?}");
        drop(std::fs::remove_dir_all(&tools));
    }

    #[cfg(target_os = "macos")]
    fn translates() -> bool {
        std::process::Command::new("xcrun")
            .args(["-sdk", "macosx", "metal-tt", "-help"])
            .output()
            .is_ok_and(|out| out.status.success())
    }

    // `metal-tt` of Xcode 16 refuses an option that later ones know.
    #[cfg(target_os = "macos")]
    #[test]
    fn xcode_16_makes_a_metal_archive() {
        if !translates() {
            return;
        }
        let tools = tools_with_xcrun(
            "xcode_16",
            r#"case " $* " in
  *" metal-tt -help "*) /usr/bin/xcrun "$@" 2>&1 | /usr/bin/grep -v -e -compress; exit 0 ;;
  *" metal-tt "*" -compress-"*) echo "metal-tt: malformed command line" >&2; exit 1 ;;
esac"#,
        );
        let printed = build_with("xcode::makes_an_archive", "macos", &tools, &[]);
        assert_eq!(warnings(&printed), Vec::<&str>::new());
        drop(std::fs::remove_dir_all(&tools));
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "run by xcode_16_makes_a_metal_archive"]
    fn makes_an_archive() {
        let report = bundle()
            .with_apple_gpu_archs(&["applegpu_g15g"])
            .build()
            .expect("a build with an archive");
        assert!(report.binary_archive.is_some_and(|path| path.is_file()));
    }

    // What `metal-tt` or the list of GPU families refuses costs the archive.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_build_goes_on_without_a_metal_archive() {
        if !translates() {
            return;
        }
        for (tag, script, told) in [
            (
                "no_translation",
                r#"case " $* " in *" metal-tt "*" -arch "*) echo "first line
second line" >&2; exit 1 ;; esac"#,
                "second line",
            ),
            (
                "no_families",
                r#"case " $* " in *" -available-archs "*) exit 0 ;; esac"#,
                "applegpu_g15g",
            ),
        ] {
            let tools = tools_with_xcrun(tag, script);
            let printed = build_with("xcode::makes_no_archive", "macos", &tools, &[]);
            let told_lines = warnings(&printed);
            assert!(
                told_lines.iter().any(|line| line.contains(told)),
                "{told_lines:?}"
            );
            drop(std::fs::remove_dir_all(&tools));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "run by a_build_goes_on_without_a_metal_archive"]
    fn makes_no_archive() {
        let report = bundle()
            .with_apple_gpu_archs(&["applegpu_g15g"])
            .build()
            .expect("a build without an archive");
        assert_eq!(report.target, PrecompileTarget::MacOsMetal);
        assert_eq!(report.binary_archive, None);
        let generated = std::fs::read_to_string(&report.generated_rs).expect("the generated code");
        assert!(
            generated.contains("metal_binary_archive: false"),
            "the app asks for no archive"
        );
    }
}
