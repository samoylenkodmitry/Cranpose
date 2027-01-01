//! Offer unpackaged desktop apps as per-user URL handlers. Windows keeps
//! the selected default. Packaged applications use their manifest instead.

use windows::{
    Storage::ApplicationData,
    Win32::Foundation::{E_ACCESSDENIED, E_INVALIDARG, ERROR_FILE_NOT_FOUND},
    core::{HRESULT, Result},
};
use windows_registry::{CURRENT_USER, Key};

use crate::app_launcher::AppSettings;

pub(super) fn register(settings: &AppSettings) {
    let Some(id) = settings.application_id.as_deref() else {
        return;
    };
    let links = settings.capabilities.links;
    if links.is_empty() || ApplicationData::Current().is_ok() {
        return;
    }
    if let Err(error) = offer(id, &settings.window_title, links) {
        log::warn!("Windows could not register the application's URL schemes: {error}");
    }
}

// Keep an existing registration from an installer or another program.
fn check_owner(key: &Key, name: &str, path: &str) -> Result<()> {
    match key.get_string(name) {
        Ok(existing) if existing.eq_ignore_ascii_case(path) => Ok(()),
        Ok(_) => Err(E_ACCESSDENIED.into()),
        Err(error) if error.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) => Ok(()),
        Err(error) => Err(error),
    }
}

fn offer(id: &str, title: &str, links: &[&str]) -> Result<()> {
    if id.is_empty()
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c))
        || title.trim().is_empty()
        || title.contains('\0')
        || !links
            .iter()
            .all(|scheme| super::incoming::valid_scheme(scheme))
    {
        return Err(E_INVALIDARG.into());
    }
    let executable = std::env::current_exe().map_err(|_| E_INVALIDARG)?;
    let exe = executable
        .to_str()
        .filter(|s| !s.contains('"'))
        .ok_or(E_INVALIDARG)?;
    let registration = CURRENT_USER.create(r"Software\RegisteredApplications")?;
    let path = format!(r"Software\Cranpose\Applications\{id}\Capabilities");
    check_owner(&registration, title, &path)?;
    let capabilities = CURRENT_USER.create(&path)?;
    capabilities.set_string("ApplicationName", title)?;
    capabilities.set_string("ApplicationDescription", format!("Open links with {title}"))?;
    capabilities.set_string("ApplicationIcon", format!(r#""{exe}",0"#))?;
    let associations = capabilities.create("URLAssociations")?;
    for scheme in links {
        let scheme = scheme.to_ascii_lowercase();
        let program = format!("{id}.URL.{scheme}");
        let class = CURRENT_USER.create(format!(r"Software\Classes\{program}"))?;
        class.set_string("", format!("URL:{title} ({scheme})"))?;
        class.set_string("URL Protocol", "")?;
        class
            .create("DefaultIcon")?
            .set_string("", format!(r#""{exe}",0"#))?;
        // A portable application may move. Quote the new path and the single
        // URL independently. The desktop launch parser publishes the link.
        class
            .create(r"shell\open\command")?
            .set_string("", format!(r#""{exe}" "%1""#))?;
        associations.set_string(scheme, program)?;
    }
    registration.set_string(title, path)
}
