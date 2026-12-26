// The versions that `apps/isolated-demo` pins. It is the canary that proves a
// release is consumable by an outside project, so it takes the published
// crates and never those of the workspace.

use std::{collections::BTreeSet, path::Path};

use super::{
    dependency_tables, dependency_version, display_version, load_toml, lock_packages,
    published_release_crates, sorted_release_dependencies, LockPackage, CRATES_IO_SOURCE,
};

const LOCK: &str = "apps/isolated-demo/Cargo.lock";

// Its manifest and its lockfile pin one version, that of the workspace. Between
// the release commit and the end of `publish.yml` they still pin the version
// before it: crates.io does not have the new one yet, so `bump_isolated_demo`
// moves them as the last step.
pub(super) fn check(
    root: &Path,
    workspace_version: &str,
    failures: &mut Vec<String>,
) -> Result<(), String> {
    let manifest = load_toml(&root.join("apps/isolated-demo/Cargo.toml"))?;
    let pins: Vec<_> = dependency_tables(&manifest)
        .into_iter()
        .flat_map(sorted_release_dependencies)
        .map(|(name, spec)| (name, dependency_version(spec)))
        .collect();
    let lockfile = load_toml(&root.join(LOCK))?;
    let packages = lock_packages(&lockfile, published_release_crates(&lockfile));

    let held: BTreeSet<_> = pins
        .iter()
        .map(|(_, version)| version.as_deref())
        .chain(packages.iter().map(|package| package.version.as_deref()))
        .collect();
    let expected = match held.first() {
        Some(&Some(version)) if held.len() == 1 && is_older(version, workspace_version) => {
            println!("apps/isolated-demo pins {version} until {workspace_version} is published");
            version
        }
        _ => workspace_version,
    };

    for (name, version) in &pins {
        if version.as_deref() != Some(expected) {
            failures.push(format!(
                "apps/isolated-demo dependency {name} is {}, expected {expected}",
                display_version(version)
            ));
        }
    }
    check_lock(&packages, expected, failures);
    Ok(())
}

// A local `[patch]`, as `cargo xtask binary-size --patch-workspace-cranpose`
// applies it, makes cargo drop the `source` and `checksum` lines. The canary
// would then be a path build that verifies nothing.
fn check_lock(packages: &[LockPackage], expected: &str, failures: &mut Vec<String>) {
    if packages.is_empty() {
        failures.push(format!("{LOCK} locks no cranpose packages"));
    }
    for package in packages {
        let name = &package.name;
        if package.source.as_deref() != Some(CRATES_IO_SOURCE) {
            let origin = package.source.as_deref().unwrap_or("a local path");
            failures.push(format!(
                "{LOCK} resolves {name} from {origin}, expected the published crate at {CRATES_IO_SOURCE}"
            ));
        } else if package.checksum.is_none() {
            failures.push(format!("{LOCK} package {name} has no checksum"));
        }
        if package.version.as_deref() != Some(expected) {
            failures.push(format!(
                "{LOCK} package {name} is {}, expected {expected}",
                display_version(&package.version)
            ));
        }
    }
}

fn is_older(version: &str, than: &str) -> bool {
    let numbers = |version: &str| -> Option<Vec<u64>> {
        version.split('.').map(|part| part.parse().ok()).collect()
    };
    matches!((numbers(version), numbers(than)), (Some(version), Some(than)) if version < than)
}
