//! The versions of Cranpose's own crates in the repository's lock files.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// Folders that hold no lock file of the repository.
const NO_LOCKS_IN: &[&str] = &["target", "node_modules"];

/// Sets the crates that `released` accepts to `version` in the root
/// `Cargo.lock`, then the same crates in every other `Cargo.lock` of the
/// repository: a benchmark or a demo with a workspace of its own builds them
/// from this repository too. Packages from a registry keep their versions.
pub(super) fn bump_lock_versions(
    root: &Path,
    version: &str,
    released: impl Fn(&str) -> bool,
) -> Result<(), String> {
    let root_lock = root.join("Cargo.lock");
    if !root_lock.exists() {
        return Err("Cargo.lock not found".to_owned());
    }
    let bumped = bump_lock(&root_lock, version, released)?;
    let mut locks = Vec::new();
    collect_nested_locks(root, &mut locks)?;
    for lock in locks {
        bump_lock(&lock, version, |name| bumped.contains(name))?;
    }
    Ok(())
}

fn collect_nested_locks(directory: &Path, locks: &mut Vec<PathBuf>) -> Result<(), String> {
    let failed = |error| format!("failed to read `{}`: {error}", directory.display());
    for entry in fs::read_dir(directory).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_directory = entry.file_type().map_err(failed)?.is_dir();
        if !is_directory || name.starts_with('.') || NO_LOCKS_IN.contains(&&*name) {
            continue;
        }
        let lock = entry.path().join("Cargo.lock");
        if lock.is_file() {
            locks.push(lock);
        }
        collect_nested_locks(&entry.path(), locks)?;
    }
    Ok(())
}

/// Sets the packages without a `source` that `released` accepts to `version`
/// and gives their names. All other lines stay as they are.
fn bump_lock(
    path: &Path,
    version: &str,
    released: impl Fn(&str) -> bool,
) -> Result<BTreeSet<String>, String> {
    const PACKAGE: &str = "[[package]]\n";
    let text = fs::read_to_string(path)
        .map_err(|error| format!("failed to read `{}`: {error}", path.display()))?;
    let mut bumped = BTreeSet::new();
    let mut entries = text.split(PACKAGE);
    let mut written = entries.next().unwrap_or_default().to_owned();
    for entry in entries {
        written.push_str(PACKAGE);
        let name = field(entry, "name").filter(|name| released(name));
        match (name, field(entry, "version"), field(entry, "source")) {
            (Some(name), Some(old), None) => {
                bumped.insert(name.to_owned());
                written.push_str(&entry.replacen(
                    &format!("\nversion = \"{old}\""),
                    &format!("\nversion = \"{version}\""),
                    1,
                ));
            }
            _ => written.push_str(entry),
        }
    }
    if written != text {
        fs::write(path, written)
            .map_err(|error| format!("failed to write `{}`: {error}", path.display()))?;
    }
    Ok(bumped)
}

/// The text of `key = "text"` on a line of its own.
fn field<'a>(entry: &'a str, key: &str) -> Option<&'a str> {
    entry.lines().find_map(|line| {
        line.strip_prefix(key)?
            .strip_prefix(" = \"")?
            .strip_suffix('"')
    })
}
