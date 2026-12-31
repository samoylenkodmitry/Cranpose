use std::rc::Rc;

use cranpose_services::{
    ExternalBrowser, UriHandler, UriHandlerError, open_system_default_uri,
    set_platform_uri_handler, validate_browser_id, validate_web_uri,
};

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
struct PlatformBrowser<T> {
    info: ExternalBrowser,
    launch: T,
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn platform_browser<T>(
    id: impl Into<String>,
    display_name: impl Into<String>,
    launch: T,
) -> PlatformBrowser<T> {
    PlatformBrowser {
        info: ExternalBrowser {
            id: id.into(),
            display_name: display_name.into(),
            is_default: false,
        },
        launch,
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn spawn_detached(command: &mut std::process::Command) -> Result<(), UriHandlerError> {
    let _child: std::process::Child = command
        .spawn()
        .map_err(|err| UriHandlerError::OpenFailed(err.to_string()))?;
    Ok(())
}

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
#[expect(
    clippy::disallowed_methods,
    reason = "OS standard application directory lookup for external browser discovery"
)]
fn os_dir_env(key: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(key).filter(|val| !val.is_empty())
}

#[cfg(any(test, target_os = "linux"))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LinuxDesktopBrowser {
    pub(crate) id: String,
    pub(crate) display_name: String,
    pub(crate) desktop_path: std::path::PathBuf,
    pub(crate) exec_line: String,
}

#[cfg(any(test, target_os = "linux"))]
#[derive(Default)]
struct DesktopEntryAccumulator {
    name: Option<String>,
    exec_line: Option<String>,
    handles_https: bool,
    no_display: bool,
    hidden: bool,
}

#[cfg(any(test, target_os = "linux"))]
impl DesktopEntryAccumulator {
    fn apply_kv(&mut self, key: &str, value: &str) {
        match key {
            "Name" if self.name.is_none() && !value.is_empty() => {
                self.name = Some(value.to_owned());
            }
            "Exec" if self.exec_line.is_none() && !value.is_empty() => {
                self.exec_line = Some(value.to_owned());
            }
            "NoDisplay" => self.no_display = value.eq_ignore_ascii_case("true"),
            "Hidden" => self.hidden = value.eq_ignore_ascii_case("true"),
            "MimeType" => {
                self.handles_https = value
                    .split(';')
                    .any(|mime| mime.trim() == "x-scheme-handler/https");
            }
            _ => {}
        }
    }
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn parse_linux_desktop_browser(
    desktop_id: &str,
    desktop_path: std::path::PathBuf,
    contents: &str,
) -> Option<LinuxDesktopBrowser> {
    let mut in_desktop_entry = false;
    let mut entry = DesktopEntryAccumulator::default();

    for line in contents.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_desktop_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_desktop_entry {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            entry.apply_kv(key.trim(), value.trim());
        }
    }

    if !entry.handles_https || entry.no_display || entry.hidden {
        return None;
    }
    Some(LinuxDesktopBrowser {
        id: desktop_id.to_owned(),
        display_name: entry.name?,
        desktop_path,
        exec_line: entry.exec_line?,
    })
}

#[cfg(any(test, target_os = "linux"))]
fn tokenize_exec_line(exec_line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in exec_line.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !in_single => escaped = true,
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            c if c.is_whitespace() && !in_single && !in_double => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            other => current.push(other),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

#[cfg(any(test, target_os = "linux"))]
pub(crate) fn expand_linux_exec_tokens(exec_line: &str, uri: &str) -> Vec<String> {
    let tokens = tokenize_exec_line(exec_line);
    let mut out = Vec::with_capacity(tokens.len() + 1);
    let mut injected_uri = false;
    for token in tokens {
        match token.as_str() {
            "%u" | "%U" | "%f" | "%F" => {
                out.push(uri.to_owned());
                injected_uri = true;
            }
            "%i" | "%c" | "%k" | "%d" | "%D" | "%n" | "%N" | "%v" | "%m" => {}
            other if other.contains("%u") || other.contains("%U") => {
                out.push(other.replace("%u", uri).replace("%U", uri));
                injected_uri = true;
            }
            _ => out.push(token),
        }
    }
    if !out.is_empty() && !injected_uri {
        out.push(uri.to_owned());
    }
    out
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        path::{Path, PathBuf},
        process::Command,
    };

    use cranpose_services::UriHandlerError;

    use super::{PlatformBrowser, os_dir_env, platform_browser};

    const KNOWN_BROWSERS: [(&str, &str, &str); 11] = [
        ("com.apple.Safari", "Safari", "Safari.app"),
        ("com.google.Chrome", "Google Chrome", "Google Chrome.app"),
        ("org.mozilla.firefox", "Firefox", "Firefox.app"),
        ("com.brave.Browser", "Brave", "Brave Browser.app"),
        ("company.thebrowser.Browser", "Arc", "Arc.app"),
        (
            "com.microsoft.edgemac",
            "Microsoft Edge",
            "Microsoft Edge.app",
        ),
        ("com.kagi.kagimacOS", "Orion", "Orion.app"),
        ("com.vivaldi.Vivaldi", "Vivaldi", "Vivaldi.app"),
        ("com.operasoftware.Opera", "Opera", "Opera.app"),
        ("org.chromium.Chromium", "Chromium", "Chromium.app"),
        ("org.chromium.Thorium", "Thorium", "Thorium.app"),
    ];

    fn app_roots() -> Vec<PathBuf> {
        let mut roots = vec![
            PathBuf::from("/Applications"),
            PathBuf::from("/System/Volumes/Preboot/Cryptexes/App/System/Applications"),
        ];
        if let Some(home) = os_dir_env("HOME") {
            roots.push(PathBuf::from(home).join("Applications"));
        }
        roots
    }

    pub(super) fn discover_entries() -> Vec<PlatformBrowser<String>> {
        let roots = app_roots();
        let mut out = Vec::new();
        for &(bundle_id, display_name, app_bundle) in &KNOWN_BROWSERS {
            if roots.iter().any(|root| root.join(app_bundle).exists()) {
                out.push(platform_browser(
                    bundle_id,
                    display_name,
                    bundle_id.to_owned(),
                ));
            }
        }
        out
    }

    pub(super) fn launch(bundle_id: &str, uri: &str) -> Result<(), UriHandlerError> {
        let status = Command::new("/usr/bin/open")
            .args(["-b", bundle_id, uri])
            .status()
            .map_err(|err| UriHandlerError::OpenFailed(err.to_string()))?;
        if status.success() {
            Ok(())
        } else {
            Err(UriHandlerError::OpenFailed(format!(
                "open -b {bundle_id} exited with status {status}"
            )))
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::{collections::BTreeSet, fs, path::PathBuf, process::Command};

    use cranpose_services::UriHandlerError;

    use super::{
        PlatformBrowser, expand_linux_exec_tokens, os_dir_env, parse_linux_desktop_browser,
        platform_browser, spawn_detached,
    };

    fn application_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(xdg_home) = os_dir_env("XDG_DATA_HOME") {
            dirs.push(PathBuf::from(xdg_home).join("applications"));
        } else if let Some(home) = os_dir_env("HOME") {
            dirs.push(PathBuf::from(home).join(".local/share/applications"));
        }
        let data_dirs = os_dir_env("XDG_DATA_DIRS").map_or_else(
            || "/usr/local/share:/usr/share".to_owned(),
            |raw| raw.to_string_lossy().into_owned(),
        );
        for dir in data_dirs.split(':').filter(|d| !d.trim().is_empty()) {
            dirs.push(PathBuf::from(dir).join("applications"));
        }
        dirs
    }

    pub(super) struct LinuxLaunchSpec {
        desktop_path: PathBuf,
        exec_line: String,
    }

    pub(super) fn discover_entries() -> Vec<PlatformBrowser<LinuxLaunchSpec>> {
        let mut seen = BTreeSet::new();
        let mut found = Vec::new();
        for dir in application_dirs() {
            let Ok(read_dir) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in read_dir.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                    continue;
                }
                let Ok(file_name) = entry.file_name().into_string() else {
                    continue;
                };
                if seen.contains(&file_name) {
                    continue;
                }
                let Ok(contents) = fs::read_to_string(&path) else {
                    seen.insert(file_name);
                    continue;
                };
                if let Some(parsed) = parse_linux_desktop_browser(&file_name, path, &contents) {
                    found.push(parsed);
                }
                seen.insert(file_name);
            }
        }
        found.sort_by(|a, b| a.display_name.cmp(&b.display_name));
        found
            .into_iter()
            .map(|entry| {
                platform_browser(
                    entry.id,
                    entry.display_name,
                    LinuxLaunchSpec {
                        desktop_path: entry.desktop_path,
                        exec_line: entry.exec_line,
                    },
                )
            })
            .collect()
    }

    pub(super) fn launch(spec: &LinuxLaunchSpec, uri: &str) -> Result<(), UriHandlerError> {
        if Command::new("gio")
            .arg("launch")
            .arg(&spec.desktop_path)
            .arg(uri)
            .spawn()
            .is_ok()
        {
            return Ok(());
        }

        let tokens = expand_linux_exec_tokens(&spec.exec_line, uri);
        let Some((program, args)) = tokens.split_first() else {
            return Err(UriHandlerError::OpenFailed(format!(
                "desktop entry {} has empty Exec line",
                spec.desktop_path.display()
            )));
        };
        spawn_detached(Command::new(program).args(args))
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::{
        path::{Path, PathBuf},
        process::Command,
    };

    use cranpose_services::UriHandlerError;

    use super::{PlatformBrowser, os_dir_env, platform_browser, spawn_detached};

    pub(super) fn discover_entries() -> Vec<PlatformBrowser<PathBuf>> {
        let candidates: [(&str, &str, &str, &str); 6] = [
            (
                "msedge",
                "Microsoft Edge",
                "ProgramFiles(x86)",
                r"Microsoft\Edge\Application\msedge.exe",
            ),
            (
                "chrome",
                "Google Chrome",
                "ProgramFiles",
                r"Google\Chrome\Application\chrome.exe",
            ),
            (
                "firefox",
                "Firefox",
                "ProgramFiles",
                r"Mozilla Firefox\firefox.exe",
            ),
            (
                "brave",
                "Brave",
                "ProgramFiles",
                r"BraveSoftware\Brave-Browser\Application\brave.exe",
            ),
            (
                "vivaldi",
                "Vivaldi",
                "LocalAppData",
                r"Vivaldi\Application\vivaldi.exe",
            ),
            (
                "opera",
                "Opera",
                "LocalAppData",
                r"Programs\Opera\opera.exe",
            ),
        ];

        let mut out = Vec::new();
        for (id, display_name, env_key, rel_path) in candidates {
            let Some(root) = os_dir_env(env_key) else {
                continue;
            };
            let exe_path = PathBuf::from(root).join(rel_path);
            if exe_path.exists() {
                out.push(platform_browser(id, display_name, exe_path));
            }
        }
        out
    }

    pub(super) fn launch(exe_path: &Path, uri: &str) -> Result<(), UriHandlerError> {
        spawn_detached(Command::new(exe_path).arg(uri))
    }
}

struct DesktopUriHandler;

impl UriHandler for DesktopUriHandler {
    fn open_uri(&self, uri: &str) -> Result<(), UriHandlerError> {
        open_system_default_uri(uri)
    }

    fn available_browsers(&self) -> Vec<ExternalBrowser> {
        #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
        {
            platform::discover_entries()
                .into_iter()
                .map(|entry| entry.info)
                .collect()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            Vec::new()
        }
    }

    fn open_uri_in_browser(&self, uri: &str, browser_id: &str) -> Result<(), UriHandlerError> {
        validate_web_uri(uri)?;
        let id = validate_browser_id(browser_id)?;
        #[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
        {
            let entry = platform::discover_entries()
                .into_iter()
                .find(|item| item.info.id == id)
                .ok_or_else(|| UriHandlerError::UnknownBrowser(id.to_owned()))?;
            platform::launch(&entry.launch, uri)
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            let _ = id;
            Err(UriHandlerError::UnsupportedPlatform(
                "selecting an external browser is not supported on this platform".into(),
            ))
        }
    }
}

pub(crate) fn register() {
    set_platform_uri_handler(Rc::new(DesktopUriHandler));
}

#[cfg(test)]
#[path = "tests/external_browsers_tests.rs"]
mod tests;
