use std::collections::BTreeSet;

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
