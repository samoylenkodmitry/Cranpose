use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use crate::{all_dependency_tables, dependency_version, display_version, load_toml, test_layout};

/// Upstream crates Cranpose ships patched under its own names
/// (forks/README.md). They keep the upstream version and publish ahead of
/// the release crates instead of in lockstep with them.
pub(crate) const FORKED_CRATES: &[&str] = &[
    "cranpose-basisu",
    "cranpose-naga",
    "cranpose-tiny-skia",
    "cranpose-wgpu",
    "cranpose-wgpu-core",
    "cranpose-wgpu-core-deps-apple",
    "cranpose-wgpu-core-deps-emscripten",
    "cranpose-wgpu-core-deps-wasm",
    "cranpose-wgpu-core-deps-linux-android-bsd",
    "cranpose-wgpu-core-deps-windows",
    "cranpose-wgpu-hal",
    "cranpose-wgpu-naga-bridge",
];

// Whether a `cranpose*` package of a published lockfile releases with
// Cranpose: every one but the forks. A fork depends only on upstream crates
// and other forks, so a fork's dependency is a fork too, also one that this
// checkout forks under another name.
pub(crate) fn published_release_crates(lockfile: &toml::Value) -> impl Fn(&str) -> bool + '_ {
    let packages: Vec<(&str, Vec<&str>)> = lockfile
        .get("package")
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_table)
        .filter_map(|package| {
            let name = package.get("name")?.as_str()?;
            let dependencies = package
                .get("dependencies")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(toml::Value::as_str)
                .map(|dependency| {
                    dependency
                        .split_once(' ')
                        .map_or(dependency, |(name, _)| name)
                })
                .collect();
            Some((name, dependencies))
        })
        .collect();
    let mut forks: BTreeSet<&str> = FORKED_CRATES.iter().copied().collect();
    loop {
        let known = forks.len();
        for (name, dependencies) in &packages {
            if forks.contains(name) {
                forks.extend(
                    dependencies
                        .iter()
                        .filter(|dependency| dependency.starts_with("cranpose")),
                );
            }
        }
        if forks.len() == known {
            break;
        }
    }
    move |name: &str| crate::is_release_crate(name) && !forks.contains(name)
}

// A released Cranpose works with the forks that it was built with. A caret
// requirement lets an app that updates its lockfile pair an old Cranpose with a
// fork made for a newer one, so each requirement on a fork is `=` its version.
pub(crate) fn check_fork_requirements(
    root: &Path,
    root_manifest: &toml::Value,
    failures: &mut Vec<String>,
) -> Result<(), String> {
    let forks = fork_manifests(&root.join("forks"))?;
    let versions: BTreeMap<&str, &str> = forks
        .iter()
        .filter_map(|(_, manifest)| {
            let package = manifest.get("package")?;
            Some((
                package.get("name")?.as_str()?,
                package.get("version")?.as_str()?,
            ))
        })
        .collect();
    let mut check = |place: &str, tables: Vec<&toml::Table>| {
        for (key, spec) in tables.into_iter().flatten() {
            let package = spec.get("package").and_then(toml::Value::as_str);
            let name = package.unwrap_or(key);
            let Some(version) = versions.get(name) else {
                continue;
            };
            let required = dependency_version(spec);
            let path_only = required.is_none() && spec.get("path").is_some();
            if !path_only && required.as_deref() != Some(format!("={version}").as_str()) {
                failures.push(format!(
                    "{place} requires {name} {}, expected ={version}",
                    display_version(&required)
                ));
            }
        }
    };
    let shared = root_manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies")?.as_table());
    check("Cargo.toml", shared.into_iter().collect());
    for member in test_layout::workspace_members(root).unwrap_or_default() {
        if let Ok(manifest) = load_toml(&root.join(&member).join("Cargo.toml")) {
            check(
                &format!("{member}/Cargo.toml"),
                all_dependency_tables(&manifest),
            );
        }
    }
    for (place, manifest) in &forks {
        check(place, all_dependency_tables(manifest));
    }
    Ok(())
}

// The manifest of each `forks/<upstream>/<crate>`, with its path from the root.
fn fork_manifests(forks: &Path) -> Result<Vec<(String, toml::Value)>, String> {
    let mut manifests = Vec::new();
    for upstream in directories(forks) {
        for name in directories(&forks.join(&upstream)) {
            let path = forks.join(&upstream).join(&name).join("Cargo.toml");
            if path.is_file() {
                let place = format!("forks/{upstream}/{name}/Cargo.toml");
                manifests.push((place, load_toml(&path)?));
            }
        }
    }
    Ok(manifests)
}

fn directories(parent: &Path) -> BTreeSet<String> {
    fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect()
}
