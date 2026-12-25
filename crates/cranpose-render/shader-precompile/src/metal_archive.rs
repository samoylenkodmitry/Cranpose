// Offline Apple GPU native machine-code binary archive builder (`metal-tt`).
//
// Translates a build-time `.metallib` (Apple AIR) into a loadable native
// `MTLBinaryArchive` containing target GPU ISA (for example `applegpu_g18p`)
// for Cranpose's `RuntimeShader` fullscreen pipeline state.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{
    analyze::fnv1a_bytes,
    build_messages::warn_once,
    metal::{AppleSdk, MetalLibOutput, format_cmd_failure, xcrun_cmd},
};

/// Render pipeline attachment and blend state translated offline by `metal-tt`
/// into an Apple `MTLBinaryArchive`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct MetalPipelineDescriptor {
    /// Metal `MTLPixelFormat` name for color attachment 0 (for example `"BGRA8Unorm"`).
    pub pixel_format: String,
    /// Multisample raster sample count (`1` for non-MSAA targets).
    pub sample_count: u32,
    /// Enables color attachment 0 blending when `true`.
    pub blending_enabled: bool,
    /// Metal RGB blend operation name (for example `"Add"`).
    pub rgb_blend_operation: String,
    /// Metal alpha blend operation name (for example `"Add"`).
    pub alpha_blend_operation: String,
    /// Metal source RGB blend factor name (for example `"One"`).
    pub source_rgb_blend_factor: String,
    /// Metal destination RGB blend factor name (for example `"OneMinusSourceAlpha"`).
    pub destination_rgb_blend_factor: String,
    /// Metal source alpha blend factor name (for example `"One"`).
    pub source_alpha_blend_factor: String,
    /// Metal destination alpha blend factor name (for example `"OneMinusSourceAlpha"`).
    pub destination_alpha_blend_factor: String,
    /// Metal depth attachment pixel format name (`"Invalid"` when unused).
    pub depth_pixel_format: String,
    /// Metal stencil attachment pixel format name (`"Invalid"` when unused).
    pub stencil_pixel_format: String,
}

impl Default for MetalPipelineDescriptor {
    fn default() -> Self {
        Self {
            pixel_format: "BGRA8Unorm".to_owned(),
            sample_count: 1,
            blending_enabled: true,
            rgb_blend_operation: "Add".to_owned(),
            alpha_blend_operation: "Add".to_owned(),
            source_rgb_blend_factor: "One".to_owned(),
            destination_rgb_blend_factor: "OneMinusSourceAlpha".to_owned(),
            source_alpha_blend_factor: "One".to_owned(),
            destination_alpha_blend_factor: "OneMinusSourceAlpha".to_owned(),
            depth_pixel_format: "Invalid".to_owned(),
            stencil_pixel_format: "Invalid".to_owned(),
        }
    }
}

impl MetalPipelineDescriptor {
    /// Returns Cranpose's canonical runtime-shader composition pipeline
    /// descriptors (`BGRA8Unorm` for SDR/sRGB displays and `RGBA8Unorm` for
    /// HDR/offscreen targets, single-sample premultiplied alpha).
    pub fn cranpose_composition_targets() -> Vec<Self> {
        vec![
            Self::default(),
            Self {
                pixel_format: "RGBA8Unorm".to_owned(),
                ..Self::default()
            },
        ]
    }

    fn append_cache_key(&self, out: &mut String) {
        use std::fmt::Write;
        write!(
            out,
            "|{}:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
            self.pixel_format,
            self.sample_count,
            u8::from(self.blending_enabled),
            self.rgb_blend_operation,
            self.alpha_blend_operation,
            self.source_rgb_blend_factor,
            self.destination_rgb_blend_factor,
            self.source_alpha_blend_factor,
            self.destination_alpha_blend_factor,
            self.depth_pixel_format,
            self.stencil_pixel_format,
        )
        .unwrap_or(());
    }
}

pub(crate) struct MetalArchiveSpec<'a> {
    pub(crate) archs: &'a [String],
    pub(crate) descriptors: &'a [MetalPipelineDescriptor],
}

pub(crate) struct BinaryArchiveOutput {
    pub(crate) path: PathBuf,
    pub(crate) archs: Vec<String>,
}

pub(crate) fn translator_available(sdk: AppleSdk) -> bool {
    if sdk == AppleSdk::IosSimulator {
        return false;
    }
    xcrun_cmd(sdk)
        .args(["--find", "metal-tt"])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn sdk_version(sdk: AppleSdk) -> Result<String, String> {
    let output = xcrun_cmd(sdk)
        .arg("--show-sdk-version")
        .output()
        .map_err(|err| format!("failed to spawn `xcrun --show-sdk-version`: {err}"))?;
    if !output.status.success() {
        return Err(format_cmd_failure("`xcrun --show-sdk-version`", &output));
    }
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if version.is_empty() {
        return Err("`xcrun --show-sdk-version` returned empty version".to_owned());
    }
    Ok(version)
}

// The first system version of the SDK's major one. A system loads the archives
// of its own and of older minor versions, and none of a newer one: macOS 27.2.1
// missed every pipeline of an archive for 27.3.
fn oldest_system_version(sdk_ver: &str) -> String {
    let major = sdk_ver
        .split_once('.')
        .map_or(sdk_ver, |(major, _minor)| major);
    format!("{major}.0")
}

// The GPU families that the installed Xcode translates for a system version.
fn available_gpu_archs(sdk: AppleSdk, system_ver: &str) -> Result<Vec<String>, String> {
    let os_name = match sdk {
        AppleSdk::Ios => "ios",
        AppleSdk::MacOs => "macos",
        AppleSdk::IosSimulator => return Ok(Vec::new()),
    };
    let output = xcrun_cmd(sdk)
        .args(["applegpu-nt", "-available-archs", os_name, system_ver])
        .output()
        .map_err(|err| format!("failed to spawn `xcrun applegpu-nt`: {err}"))?;
    if !output.status.success() {
        return Err(format_cmd_failure(
            "`xcrun applegpu-nt -available-archs`",
            &output,
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .map(ToOwned::to_owned)
        .collect())
}

// Makes an archive smaller. Xcode 16 has no such option.
const COMPRESS_OPTION: &str = "-compress-resources";

fn knows_option(sdk: AppleSdk, option: &str) -> bool {
    xcrun_cmd(sdk)
        .args(["metal-tt", "-help"])
        .output()
        .is_ok_and(|out| {
            [out.stdout, out.stderr].iter().any(|help| {
                String::from_utf8_lossy(help)
                    .split_whitespace()
                    .any(|word| word == option)
            })
        })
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

fn resolved_descriptors(
    requested: &[MetalPipelineDescriptor],
) -> Result<Vec<MetalPipelineDescriptor>, String> {
    let source = if requested.is_empty() {
        std::slice::from_ref(&MetalPipelineDescriptor::default()).to_vec()
    } else {
        requested.to_vec()
    };
    let mut unique = Vec::with_capacity(source.len());
    for desc in source {
        if desc.sample_count == 0 {
            return Err(format!(
                "invalid MetalPipelineDescriptor sample_count 0 for pixel format `{}`",
                desc.pixel_format
            ));
        }
        if !unique.contains(&desc) {
            unique.push(desc);
        }
    }
    Ok(unique)
}

fn build_pipeline_script(lib: &MetalLibOutput, descriptors: &[MetalPipelineDescriptor]) -> String {
    let lib_path = json_escape(&lib.path.to_string_lossy());
    let mut out = String::with_capacity(512 + lib.fragment_entries.len() * descriptors.len() * 640);
    out.push_str(&format!(
        "{{\
        \"version\":{{\"major\":0,\"minor\":3,\"sub_minor\":0}},\
        \"generator\":\"MetalFramework\",\
        \"libraries\":{{\"paths\":[{{\"label\":\"lib\",\"path\":{lib_path}}}]}},\
        \"pipelines\":{{\"render_pipelines\":["
    ));
    let mut emitted = 0usize;
    for frag in &lib.fragment_entries {
        let vs = json_escape(&format!("alias:lib#{}", lib.vertex_entry));
        let fs = json_escape(&format!("alias:lib#{frag}"));
        for desc in descriptors {
            if emitted > 0 {
                out.push(',');
            }
            emitted += 1;
            let pixel_format = json_escape(&desc.pixel_format);
            let alpha_op = json_escape(&desc.alpha_blend_operation);
            let rgb_op = json_escape(&desc.rgb_blend_operation);
            let dst_alpha = json_escape(&desc.destination_alpha_blend_factor);
            let dst_rgb = json_escape(&desc.destination_rgb_blend_factor);
            let src_alpha = json_escape(&desc.source_alpha_blend_factor);
            let src_rgb = json_escape(&desc.source_rgb_blend_factor);
            let depth_fmt = json_escape(&desc.depth_pixel_format);
            let stencil_fmt = json_escape(&desc.stencil_pixel_format);
            let sample_count = desc.sample_count;
            let blending_enabled = desc.blending_enabled;
            out.push_str(&format!(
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
                \"raster_sample_count\":{sample_count},\
                \"color_attachments\":[{{\
                    \"pixel_format\":{pixel_format},\
                    \"write_mask\":\"All\",\
                    \"blending_enabled\":{blending_enabled},\
                    \"alpha_blend_operation\":{alpha_op},\
                    \"rgb_blend_operation\":{rgb_op},\
                    \"destination_alpha_blend_factor\":{dst_alpha},\
                    \"destination_rgb_blend_factor\":{dst_rgb},\
                    \"source_alpha_blend_factor\":{src_alpha},\
                    \"source_rgb_blend_factor\":{src_rgb}\
                }}],\
                \"depth_attachment_pixel_format\":{depth_fmt},\
                \"stencil_attachment_pixel_format\":{stencil_fmt},\
                \"support_indirect_command_buffers\":false,\
                \"support_adding_vertex_binary_functions\":false,\
                \"support_adding_fragment_binary_functions\":false\
                }}"
            ));
        }
    }
    out.push_str("]}}");
    out
}

fn filter_supported_archs(
    sdk: AppleSdk,
    system_ver: &str,
    requested_archs: &[String],
) -> Result<Vec<String>, String> {
    let supported = available_gpu_archs(sdk, system_ver)?;
    let mut archs = Vec::new();
    for arch in requested_archs {
        if supported.contains(arch) && !archs.contains(arch) {
            archs.push(arch.clone());
        }
    }
    if archs.is_empty() {
        return Err(format!(
            "`xcrun applegpu-nt` lists none of {requested_archs:?} for the system version {system_ver}"
        ));
    }
    Ok(archs)
}

fn run_metal_tt(
    sdk: AppleSdk,
    system_ver: &str,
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
    let mut cmd = xcrun_cmd(sdk);
    cmd.arg("metal-tt");
    for arch in archs {
        cmd.arg("-arch").arg(arch);
    }
    cmd.args([version_flag, system_ver, "-pack-reflections"]);
    if knows_option(sdk, COMPRESS_OPTION) {
        cmd.arg(COMPRESS_OPTION);
    }
    cmd.arg(script_path).arg("-o").arg(tmp_archive);

    let output = cmd
        .output()
        .map_err(|err| format!("failed to spawn `xcrun metal-tt`: {err}"))?;
    if !output.status.success() {
        return Err(format_cmd_failure(
            &format!("`xcrun metal-tt` for `{bundle_name}` ({archs:?})"),
            &output,
        ));
    }
    Ok(())
}

// The archive of `spec`, or none where the installed Xcode does not make it:
// an app runs without one.
pub(crate) fn compile_binary_archive(
    sdk: AppleSdk,
    bundle_name: &str,
    out_dir: &Path,
    lib: &MetalLibOutput,
    spec: &MetalArchiveSpec<'_>,
) -> Result<Option<BinaryArchiveOutput>, String> {
    if spec.archs.is_empty() || !translator_available(sdk) {
        return Ok(None);
    }
    let descriptors = resolved_descriptors(spec.descriptors)?;
    match translate_archive(sdk, bundle_name, out_dir, lib, spec.archs, &descriptors) {
        Ok(archive) => Ok(Some(archive)),
        Err(error) => {
            warn_once(format!(
                "no Metal archive for `{bundle_name}`, so the GPU driver translates its shaders when the app starts and the first start takes longer: {error}"
            ));
            Ok(None)
        }
    }
}

fn translate_archive(
    sdk: AppleSdk,
    bundle_name: &str,
    out_dir: &Path,
    lib: &MetalLibOutput,
    requested_archs: &[String],
    descriptors: &[MetalPipelineDescriptor],
) -> Result<BinaryArchiveOutput, String> {
    let sdk_ver = sdk_version(sdk)?;
    let system_ver = oldest_system_version(&sdk_ver);
    let archs = filter_supported_archs(sdk, &system_ver, requested_archs)?;

    let mut key_buf = format!(
        "{}:{sdk_ver}:{system_ver}:{:016x}",
        sdk.sdk_name(),
        lib.library_hash
    );
    for arch in &archs {
        key_buf.push(':');
        key_buf.push_str(arch);
    }
    for desc in descriptors {
        desc.append_cache_key(&mut key_buf);
    }
    let archive_hash = fnv1a_bytes(key_buf.as_bytes());
    let archive_path = out_dir.join(format!("{bundle_name}_{archive_hash:016x}.binary.metallib"));
    if !archive_path.exists() {
        let script_path = out_dir.join(format!("{bundle_name}_{archive_hash:016x}.mtlp-json"));
        let tmp_archive = out_dir.join(format!(
            "{bundle_name}_{archive_hash:016x}.binary.metallib.tmp"
        ));
        fs::write(&script_path, build_pipeline_script(lib, descriptors))
            .map_err(|err| format!("write `{}` failed: {err}", script_path.display()))?;
        let translated = run_metal_tt(
            sdk,
            &system_ver,
            bundle_name,
            &archs,
            &script_path,
            &tmp_archive,
        );
        drop(fs::remove_file(&script_path));
        if let Err(err) = translated {
            drop(fs::remove_file(&tmp_archive));
            return Err(err);
        }
        fs::rename(&tmp_archive, &archive_path)
            .map_err(|err| format!("rename `{}` failed: {err}", archive_path.display()))?;
    }

    Ok(BinaryArchiveOutput {
        path: archive_path,
        archs,
    })
}
