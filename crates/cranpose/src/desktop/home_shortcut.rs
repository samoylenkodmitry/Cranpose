//! Desktop launcher and home-screen shortcut creation:
//! - **macOS**: writes a `.webloc` XML property list to `~/Desktop/`.
//! - **Linux**: writes an XDG `.desktop` entry to `$XDG_DATA_HOME/applications/`
//!   (and an optional PNG icon to `$XDG_DATA_HOME/icons/hicolor/256x256/apps/`).
//! - **Windows**: writes a `.url` Internet Shortcut to `%USERPROFILE%\Desktop\`.

#[cfg(any(test, target_os = "linux"))]
use std::path::Path;
use std::{fs, path::PathBuf, sync::Arc};

use cranpose_services::{
    HomeShortcutBackend, HomeShortcutError, HomeShortcutOutcome, HomeShortcutRequest,
    set_platform_home_shortcut,
};

pub(crate) fn sanitize_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_alphanumeric() || matches!(ch, ' ' | '-' | '_') {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches(|c: char| c == ' ' || c == '_' || c == '.');
    if trimmed.is_empty() {
        "shortcut".to_owned()
    } else {
        trimmed.chars().take(64).collect()
    }
}

#[cfg(any(test, target_os = "macos"))]
fn escape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(any(test, target_os = "macos"))]
pub(crate) fn format_macos_webloc(uri: &str) -> String {
    let escaped = escape_xml(uri);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>URL</key>\n\
         \t<string>{escaped}</string>\n\
         </dict>\n\
         </plist>\n"
    )
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn format_linux_desktop_entry(
    label: &str,
    uri: &str,
    icon_path: Option<&Path>,
) -> String {
    let safe_label = label.replace(['\r', '\n'], " ");
    let quoted_uri = uri.replace('\'', "'\\''");
    let mut entry = format!(
        "[Desktop Entry]\n\
         Version=1.0\n\
         Type=Application\n\
         Name={safe_label}\n\
         Exec=xdg-open '{quoted_uri}'\n\
         Terminal=false\n"
    );
    if let Some(icon) = icon_path {
        entry.push_str("Icon=");
        entry.push_str(&icon.display().to_string());
        entry.push('\n');
    }
    entry
}

#[cfg(any(test, target_os = "windows"))]
pub(crate) fn format_windows_url(uri: &str) -> String {
    format!("[InternetShortcut]\r\nURL={uri}\r\n")
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
#[expect(
    clippy::disallowed_methods,
    reason = "reads OS user-directory environment variable, not a CRANPOSE_* switch"
)]
fn os_dir_env(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(target_os = "macos")]
fn write_platform_shortcut(request: &HomeShortcutRequest) -> Result<(), HomeShortcutError> {
    let home = os_dir_env("HOME")
        .ok_or_else(|| HomeShortcutError::Failed("HOME directory is unset".into()))?;
    let desktop = home.join("Desktop");
    fs::create_dir_all(&desktop)
        .map_err(|err| HomeShortcutError::Failed(format!("desktop directory: {err}")))?;
    let path = desktop.join(format!("{}.webloc", sanitize_stem(&request.label)));
    fs::write(&path, format_macos_webloc(&request.uri))
        .map_err(|err| HomeShortcutError::Failed(format!("write webloc: {err}")))?;
    Ok(())
}

#[cfg(target_os = "linux")]
fn write_platform_shortcut(request: &HomeShortcutRequest) -> Result<(), HomeShortcutError> {
    let data_home = os_dir_env("XDG_DATA_HOME")
        .or_else(|| os_dir_env("HOME").map(|home| home.join(".local/share")))
        .ok_or_else(|| HomeShortcutError::Failed("XDG_DATA_HOME and HOME are unset".into()))?;
    let stem = format!("cranpose-shortcut-{}", sanitize_stem(&request.id));
    let icon_path = if let Some(png) = request.icon_png.as_deref() {
        let icons_dir = data_home.join("icons/hicolor/256x256/apps");
        fs::create_dir_all(&icons_dir)
            .map_err(|err| HomeShortcutError::Failed(format!("icons directory: {err}")))?;
        let path = icons_dir.join(format!("{stem}.png"));
        fs::write(&path, png)
            .map_err(|err| HomeShortcutError::Failed(format!("write icon: {err}")))?;
        Some(path)
    } else {
        None
    };
    let apps_dir = data_home.join("applications");
    fs::create_dir_all(&apps_dir)
        .map_err(|err| HomeShortcutError::Failed(format!("applications directory: {err}")))?;
    let desktop_path = apps_dir.join(format!("{stem}.desktop"));
    fs::write(
        &desktop_path,
        format_linux_desktop_entry(&request.label, &request.uri, icon_path.as_deref()),
    )
    .map_err(|err| HomeShortcutError::Failed(format!("write desktop entry: {err}")))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn write_platform_shortcut(request: &HomeShortcutRequest) -> Result<(), HomeShortcutError> {
    let profile = os_dir_env("USERPROFILE")
        .ok_or_else(|| HomeShortcutError::Failed("USERPROFILE directory is unset".into()))?;
    let desktop = profile.join("Desktop");
    fs::create_dir_all(&desktop)
        .map_err(|err| HomeShortcutError::Failed(format!("desktop directory: {err}")))?;
    let path = desktop.join(format!("{}.url", sanitize_stem(&request.label)));
    fs::write(&path, format_windows_url(&request.uri))
        .map_err(|err| HomeShortcutError::Failed(format!("write url shortcut: {err}")))?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn write_platform_shortcut(_request: &HomeShortcutRequest) -> Result<(), HomeShortcutError> {
    Err(HomeShortcutError::Unsupported)
}

struct DesktopHomeShortcut;

impl HomeShortcutBackend for DesktopHomeShortcut {
    fn supports_home_shortcut(&self) -> bool {
        cfg!(any(
            target_os = "macos",
            target_os = "linux",
            target_os = "windows"
        ))
    }

    fn pin_shortcut(
        &self,
        request: &HomeShortcutRequest,
    ) -> Result<HomeShortcutOutcome, HomeShortcutError> {
        write_platform_shortcut(request)?;
        Ok(HomeShortcutOutcome::Pinned)
    }
}

pub(crate) fn register() {
    set_platform_home_shortcut(Arc::new(DesktopHomeShortcut));
}

#[cfg(test)]
#[path = "tests/home_shortcut_tests.rs"]
mod tests;
