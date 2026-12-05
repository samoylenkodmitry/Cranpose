// Offline Apple GPU native machine-code binary archive builder (`metal-tt`).
//
// Translates a build-time `.metallib` (Apple AIR) into a loadable native
// `MTLBinaryArchive` containing target GPU ISA (for example `applegpu_g18p`)
// for Cranpose's `RuntimeShader` fullscreen pipeline state.

use std::{
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{
    analyze::fnv1a_bytes,
    metal::{AppleSdk, MetalLibOutput},
};

pub(crate) struct BinaryArchiveOutput {
    pub(crate) path: PathBuf,
    pub(crate) archs: Vec<String>,
}

pub(crate) fn translator_available(sdk: AppleSdk) -> bool {
    if sdk == AppleSdk::IosSimulator {
        return false;
    }
    Command::new("xcrun")
        .args(["-sdk", sdk.sdk_name(), "--find", "metal-tt"])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn sdk_version(sdk: AppleSdk) -> Result<String, String> {
    let output = Command::new("xcrun")
        .args(["-sdk", sdk.sdk_name(), "--show-sdk-version"])
        .output()
        .map_err(|err| format!("failed to spawn `xcrun --show-sdk-version`: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "`xcrun --show-sdk-version` failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if version.is_empty() {
        return Err("`xcrun --show-sdk-version` returned empty version".to_owned());
    }
    Ok(version)
}

fn available_gpu_archs(sdk: AppleSdk, sdk_ver: &str) -> Vec<String> {
    let os_name = match sdk {
        AppleSdk::Ios => "ios",
        AppleSdk::MacOs => "macos",
        AppleSdk::IosSimulator => return Vec::new(),
    };
    let Ok(output) = Command::new("xcrun")
        .args([
            "-sdk",
            sdk.sdk_name(),
            "applegpu-nt",
            "-available-archs",
            os_name,
            sdk_ver,
        ])
        .output()
    else {
        return Vec::new();
    };
    if !output.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(ToOwned::to_owned)
        .collect()
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// Emits a `MetalFramework` `.mtlp-json` pipeline script matching Cranpose's
// fixed `RuntimeShader` fullscreen render pipeline state (`BGRA8Unorm` with
// premultiplied alpha blending and no vertex descriptor or depth attachment).
fn build_pipeline_script(lib: &MetalLibOutput) -> String {
    let lib_path = json_escape(&lib.path.to_string_lossy());
    let mut out = String::with_capacity(512 + lib.fragment_entries.len() * 640);
    let _ = write!(
        out,
        "{{\
        \"version\":{{\"major\":0,\"minor\":3,\"sub_minor\":0}},\
        \"generator\":\"MetalFramework\",\
        \"libraries\":{{\"paths\":[{{\"label\":\"lib\",\"path\":{lib_path}}}]}},\
        \"pipelines\":{{\"render_pipelines\":["
    );
    for (idx, frag) in lib.fragment_entries.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let vs = json_escape(&format!("alias:lib#{}", lib.vertex_entry));
        let fs = json_escape(&format!("alias:lib#{frag}"));
        let _ = write!(
            out,
            "{{\
            \"vertex_function\":{vs},\
            \"fragment_function\":{fs},\
            \"max_vertex_call_stack_depth\":1,\
            \"max_fragment_call_stack_depth\":1,\
            \"input_primitive_topology\":\"Unspecified\",\
            \"max_tessellation_factor\":16,\
            \"tessellation_factor_scale_enabled\":false,\
            \"tessellation_factor_format\":\"Half\",\
            \"tessellation_control_point_index_type\":\"None\",\
            \"tessellation_factor_step_function\":\"Constant\",\
            \"tessellation_output_winding_order\":\"Clockwise\",\
            \"tessellation_partition_mode\":\"Pow2\",\
            \"max_vertex_amplification_count\":1,\
            \"rasterization_enabled\":true,\
            \"alpha_to_coverage_enabled\":false,\
            \"alpha_to_one_enabled\":false,\
            \"raster_sample_count\":1,\
            \"color_attachments\":[{{\
                \"pixel_format\":\"BGRA8Unorm\",\
                \"write_mask\":\"All\",\
                \"blending_enabled\":true,\
                \"alpha_blend_operation\":\"Add\",\
                \"rgb_blend_operation\":\"Add\",\
                \"destination_alpha_blend_factor\":\"OneMinusSourceAlpha\",\
                \"destination_rgb_blend_factor\":\"OneMinusSourceAlpha\",\
                \"source_alpha_blend_factor\":\"One\",\
                \"source_rgb_blend_factor\":\"One\"\
            }}],\
            \"depth_attachment_pixel_format\":\"Invalid\",\
            \"stencil_attachment_pixel_format\":\"Invalid\",\
            \"support_indirect_command_buffers\":false,\
            \"support_adding_vertex_binary_functions\":false,\
            \"support_adding_fragment_binary_functions\":false\
            }}"
        );
    }
    out.push_str("]}}");
    out
}

fn filter_supported_archs(sdk: AppleSdk, sdk_ver: &str, requested_archs: &[String]) -> Vec<String> {
    let supported = available_gpu_archs(sdk, sdk_ver);
    let mut archs = Vec::new();
    for arch in requested_archs {
        let supported_arch = supported.is_empty() || supported.iter().any(|s| s == arch);
        if supported_arch && !archs.iter().any(|existing| existing == arch) {
            archs.push(arch.clone());
        }
    }
    archs
}

fn run_metal_tt(
    sdk: AppleSdk,
    sdk_ver: &str,
    bundle_name: &str,
    archs: &[String],
    script_path: &Path,
    tmp_archive: &Path,
) -> Result<(), String> {
    let version_flag = match sdk {
        AppleSdk::Ios => "-ios-version-min",
        AppleSdk::MacOs => "-macos-version-min",
        AppleSdk::IosSimulator => return Err("iOS simulator has no metal-tt target".to_owned()),
    };
    let mut cmd = Command::new("xcrun");
    cmd.args(["-sdk", sdk.sdk_name(), "metal-tt"]);
    for arch in archs {
        cmd.arg("-arch").arg(arch);
    }
    cmd.args([
        version_flag,
        sdk_ver,
        "-pack-reflections",
        "-compress-resources",
    ])
    .arg(script_path)
    .arg("-o")
    .arg(tmp_archive);

    let output = cmd
        .output()
        .map_err(|err| format!("failed to spawn `xcrun metal-tt`: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "`xcrun metal-tt` failed for `{bundle_name}` ({archs:?}):\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(())
}

pub(crate) fn compile_binary_archive(
    sdk: AppleSdk,
    bundle_name: &str,
    out_dir: &Path,
    lib: &MetalLibOutput,
    requested_archs: &[String],
) -> Result<Option<BinaryArchiveOutput>, String> {
    if requested_archs.is_empty() || !translator_available(sdk) {
        return Ok(None);
    }
    let sdk_ver = sdk_version(sdk)?;
    let archs = filter_supported_archs(sdk, &sdk_ver, requested_archs);
    if archs.is_empty() {
        return Ok(None);
    }

    let mut key_buf = format!("{}:{}:{:016x}", sdk.sdk_name(), sdk_ver, lib.library_hash);
    for arch in &archs {
        key_buf.push(':');
        key_buf.push_str(arch);
    }
    let archive_hash = fnv1a_bytes(key_buf.as_bytes());
    let archive_path = out_dir.join(format!("{bundle_name}_{archive_hash:016x}.binary.metallib"));
    if !archive_path.exists() {
        let script_path = out_dir.join(format!("{bundle_name}_{archive_hash:016x}.mtlp-json"));
        let tmp_archive = out_dir.join(format!(
            "{bundle_name}_{archive_hash:016x}.binary.metallib.tmp"
        ));
        fs::write(&script_path, build_pipeline_script(lib))
            .map_err(|err| format!("write `{}` failed: {err}", script_path.display()))?;
        let translated = run_metal_tt(
            sdk,
            &sdk_ver,
            bundle_name,
            &archs,
            &script_path,
            &tmp_archive,
        );
        let _ = fs::remove_file(&script_path);
        if let Err(err) = translated {
            let _ = fs::remove_file(&tmp_archive);
            return Err(err);
        }
        fs::rename(&tmp_archive, &archive_path)
            .map_err(|err| format!("rename `{}` failed: {err}", archive_path.display()))?;
    }

    Ok(Some(BinaryArchiveOutput {
        path: archive_path,
        archs,
    }))
}
