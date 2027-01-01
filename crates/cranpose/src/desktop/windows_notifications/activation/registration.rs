//! Per-user notification registration for an unpackaged application.
//! An installer may already own the AppUserModelId. Preserve its activator.

use windows::{
    Win32::Foundation::{E_ACCESSDENIED, E_INVALIDARG, ERROR_FILE_NOT_FOUND},
    core::{GUID, HRESULT, Result},
};
use windows_registry::{CURRENT_USER, Key};

const OWNER: &str = "CranposeNotificationAppId";
const ACTIVATOR: &str = "CustomActivator";

fn app(id: &str) -> Result<Key> {
    CURRENT_USER.create(format!(r"Software\Classes\AppUserModelId\{id}"))
}

fn server(class: GUID) -> String {
    format!(r"Software\Classes\CLSID\{{{class:?}}}\LocalServer32")
}

pub(super) fn identity(id: &str) -> Result<GUID> {
    let existing = match app(id)?.get_string(ACTIVATOR) {
        Ok(value) => value,
        Err(error) if error.code() == HRESULT::from_win32(ERROR_FILE_NOT_FOUND.0) => {
            return GUID::new();
        }
        Err(error) => return Err(error),
    };
    let class = existing
        .strip_prefix('{')
        .and_then(|s| s.strip_suffix('}'))
        .ok_or(E_INVALIDARG)
        .and_then(|s| GUID::try_from(s).map_err(|_| E_INVALIDARG))?;
    let key = CURRENT_USER.open(server(class))?;
    if key.get_string(OWNER)? != id {
        return Err(E_ACCESSDENIED.into());
    }
    Ok(class)
}

pub(super) fn install(id: &str, class: GUID) -> Result<()> {
    let exe = std::env::current_exe().map_err(|_| E_INVALIDARG)?;
    let exe = exe
        .to_str()
        .filter(|s| !s.contains('"'))
        .ok_or(E_INVALIDARG)?;
    let key = CURRENT_USER.create(server(class))?;
    key.set_string(OWNER, id)?;
    // A portable app may move between starts. Windows supplies the action and
    // reply through COM, never through command line or protocol parameters.
    key.set_string("", format!(r#""{exe}" {}"#, super::LAUNCH))?;
    app(id)?.set_string(ACTIVATOR, format!("{{{class:?}}}"))
}
