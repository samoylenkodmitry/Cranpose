use std::path::PathBuf;
#[cfg(all(feature = "ios", target_os = "ios"))]
use std::sync::OnceLock;

use cranpose_services::PlatformDirectories;

const PIPELINE_CACHE_FILE_NAME: &str = "pipeline-cache.bin";

#[cfg(all(feature = "ios", target_os = "ios"))]
static IOS_APP_GROUP: OnceLock<String> = OnceLock::new();

#[cfg(all(feature = "ios", target_os = "ios"))]
pub(crate) fn set_ios_app_group(group_id: &str) {
    if !group_id.is_empty() {
        let _ = IOS_APP_GROUP.set(group_id.to_owned());
    }
}

#[cfg(all(feature = "ios", target_os = "ios"))]
fn ios_shared_cache_dir() -> Option<PathBuf> {
    let group_id = IOS_APP_GROUP.get()?;
    let ns_group = objc2_foundation::NSString::from_str(group_id);
    let url = objc2_foundation::NSFileManager::defaultManager()
        .containerURLForSecurityApplicationGroupIdentifier(&ns_group)?;
    let path = url.path()?.to_string();
    if path.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(path)
            .join("Library")
            .join("Application Support")
            .join("cranpose"),
    )
}

#[cfg(not(all(feature = "ios", target_os = "ios")))]
fn ios_shared_cache_dir() -> Option<PathBuf> {
    None
}

fn cache_file(directories: &PlatformDirectories) -> PathBuf {
    ios_shared_cache_dir()
        .unwrap_or_else(|| directories.data.clone())
        .join(PIPELINE_CACHE_FILE_NAME)
}

pub(crate) fn publish() {
    #[cfg(feature = "renderer-wgpu")]
    cranpose_render_wgpu::precompiled_shaders::register_bundled_metal_archives();
    if let Some(shared) = ios_shared_cache_dir() {
        hand_to_renderer(shared.join(PIPELINE_CACHE_FILE_NAME));
        return;
    }
    let Ok(directories) = cranpose_services::application_directories() else {
        return;
    };
    hand_to_renderer(cache_file(&directories));
}

#[cfg(feature = "renderer-wgpu")]
fn hand_to_renderer(path: PathBuf) {
    cranpose_render_wgpu::pipeline_disk_cache::set_file_path(path);
}

#[cfg(not(feature = "renderer-wgpu"))]
fn hand_to_renderer(_path: PathBuf) {}

#[cfg(test)]
#[path = "tests/pipeline_cache_file_tests.rs"]
mod tests;
