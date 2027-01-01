use std::{collections::BTreeSet, fs, path::Path};

use super::{
    bump_release_version_at, check_fork_requirements, check_root_lock_versions, load_toml,
    resolve_publish_order, unique_temp_dir,
};

fn write_member(root: &Path, dir: &str, name: &str, version_line: &str) {
    let member = root.join(dir);
    fs::create_dir_all(&member).expect("create member");
    fs::write(
        member.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\n{version_line}\n"),
    )
    .expect("write member manifest");
}

fn write_workspace(root: &Path, version: &str, lock_version: &str) {
    fs::write(
        root.join("Cargo.toml"),
        format!(
            "[workspace]\n\
             members = [\"crates/coroflow\", \"apps/demo\"]\n\
             \n\
             [workspace.package]\n\
             version = \"{version}\"\n\
             \n\
             [workspace.dependencies]\n\
             coroflow = {{ path = \"crates/coroflow\", version = \"{version}\" }}\n\
             cranpose-coroflow = {{ path = \"crates/cranpose-coroflow\", version = \"{version}\" }}\n\
             log = \"0.4\"\n"
        ),
    )
    .expect("write root manifest");
    write_member(
        root,
        "crates/coroflow",
        "coroflow",
        "version.workspace = true",
    );
    write_member(
        root,
        "apps/demo",
        "demo",
        &format!("version = \"{version}\""),
    );
    fs::write(
        root.join("Cargo.lock"),
        format!(
            "version = 4\n\n\
             [[package]]\nname = \"coroflow\"\nversion = \"{lock_version}\"\n\n\
             [[package]]\nname = \"demo\"\nversion = \"{version}\"\n\n\
             [[package]]\nname = \"log\"\nversion = \"0.4.0\"\n"
        ),
    )
    .expect("write root lock");
}

#[test]
fn a_release_bumps_every_member_that_inherits_the_workspace_version() {
    let root = unique_temp_dir();
    write_workspace(&root, "0.1.104", "0.1.104");

    bump_release_version_at(&root, "v0.1.105").expect("bump must succeed");

    let lock = fs::read_to_string(root.join("Cargo.lock")).expect("read lock");
    assert!(
        lock.contains("name = \"coroflow\"\nversion = \"0.1.105\""),
        "a member inheriting the workspace version follows it: {lock}"
    );
    assert!(
        lock.contains("name = \"demo\"\nversion = \"0.1.104\""),
        "a member with a version of its own keeps it: {lock}"
    );
    assert!(
        lock.contains("name = \"log\"\nversion = \"0.4.0\""),
        "a dependency is left alone: {lock}"
    );
}

#[test]
fn a_release_bumps_its_crates_in_the_lock_of_a_nested_workspace() {
    let root = unique_temp_dir();
    write_workspace(&root, "0.1.104", "0.1.104");
    let nested = |dir: &str| {
        let lock = root.join(dir).join("Cargo.lock");
        fs::create_dir_all(lock.parent().expect("a parent")).expect("create nested workspace");
        fs::write(
            &lock,
            "version = 4\n\n\
             [[package]]\nname = \"coroflow\"\nversion = \"0.1.103\"\ndependencies = [\n \"log\",\n]\n\n\
             [[package]]\nname = \"cranpose-bench\"\nversion = \"0.1.104\"\n\n\
             [[package]]\nname = \"cranpose-coroflow\"\nversion = \"0.1.104\"\nsource = \"registry\"\n",
        )
        .expect("write nested lock");
        lock
    };
    let bench = nested("benchmarks/bench");
    let built = nested("benchmarks/bench/target/package/bench");

    bump_release_version_at(&root, "v0.1.105").expect("bump must succeed");

    let lock = fs::read_to_string(bench).expect("read nested lock");
    assert!(
        lock.contains("name = \"coroflow\"\nversion = \"0.1.105\"\ndependencies"),
        "a crate of this repository follows the release: {lock}"
    );
    assert!(
        lock.contains("name = \"cranpose-bench\"\nversion = \"0.1.104\""),
        "a package of the nested workspace alone keeps its version: {lock}"
    );
    assert!(
        lock.contains("name = \"cranpose-coroflow\"\nversion = \"0.1.104\"\nsource"),
        "a crate from a registry keeps its version: {lock}"
    );
    let built = fs::read_to_string(built).expect("read lock of a build");
    assert!(
        built.contains("version = \"0.1.103\""),
        "build output is left alone: {built}"
    );
}

#[test]
fn a_release_bumps_every_release_crate_in_workspace_dependencies() {
    let root = unique_temp_dir();
    write_workspace(&root, "0.1.104", "0.1.104");

    bump_release_version_at(&root, "v0.1.105").expect("bump must succeed");

    let manifest = fs::read_to_string(root.join("Cargo.toml")).expect("read root manifest");
    for entry in [
        r#"coroflow = { path = "crates/coroflow", version = "0.1.105" }"#,
        r#"cranpose-coroflow = { path = "crates/cranpose-coroflow", version = "0.1.105" }"#,
    ] {
        assert!(
            manifest.contains(entry),
            "missing `{entry}` in:\n{manifest}"
        );
    }
    assert!(
        manifest.contains("log = \"0.4\""),
        "a third-party dependency is left alone: {manifest}"
    );
}

#[test]
fn the_root_lock_check_reports_a_member_left_at_an_old_version() {
    let root = unique_temp_dir();
    write_workspace(&root, "0.1.105", "0.1.104");
    let mut failures = Vec::new();

    check_root_lock_versions(&root, &BTreeSet::new(), "0.1.105", &mut failures)
        .expect("the lock parses");

    assert_eq!(
        failures,
        vec!["Cargo.lock package coroflow has 0.1.104, expected 0.1.105".to_owned()]
    );
}

#[test]
fn the_publish_order_leaves_out_crates_that_are_not_published() {
    let metadata = r#"{
        "workspace_members": ["cranpose-core 0.1.0", "cranpose-coroflow 0.1.0", "cranpose 0.1.0"],
        "packages": [
            {"id": "cranpose-core 0.1.0", "name": "cranpose-core", "dependencies": []},
            {"id": "cranpose-coroflow 0.1.0", "name": "cranpose-coroflow", "publish": [],
             "dependencies": [{"name": "cranpose-core", "kind": null}]},
            {"id": "cranpose 0.1.0", "name": "cranpose", "publish": null,
             "dependencies": [{"name": "cranpose-core", "kind": null}]}
        ]
    }"#;

    let order = resolve_publish_order(metadata).expect("the order resolves");

    assert_eq!(
        order,
        vec!["cranpose-core".to_owned(), "cranpose".to_owned()]
    );
}

#[test]
fn coroflow_is_published_before_the_crates_that_use_it() {
    let metadata = r#"{
        "workspace_members": ["cranpose-coroflow 0.1.0", "coroflow 0.1.0", "coroflow-demo 0.1.0"],
        "packages": [
            {"id": "cranpose-coroflow 0.1.0", "name": "cranpose-coroflow",
             "dependencies": [{"name": "coroflow", "kind": null}]},
            {"id": "coroflow 0.1.0", "name": "coroflow", "dependencies": []},
            {"id": "coroflow-demo 0.1.0", "name": "coroflow-demo",
             "dependencies": [{"name": "cranpose-coroflow", "kind": null}]}
        ]
    }"#;

    let order = resolve_publish_order(metadata).expect("the order resolves");

    assert_eq!(
        order,
        vec!["coroflow".to_owned(), "cranpose-coroflow".to_owned()],
        "coroflow is released with Cranpose; other crates are not"
    );
}

const DEV_DEPENDENCY_METADATA: &str = r#"{
    "workspace_members": ["cranpose-gl-templates 0.1.0", "cranpose-ui-graphics 0.1.0"],
    "packages": [
        {"id": "cranpose-gl-templates 0.1.0", "name": "cranpose-gl-templates",
         "dependencies": [{"name": "cranpose-ui-graphics", "kind": "dev", "req": "REQ"}]},
        {"id": "cranpose-ui-graphics 0.1.0", "name": "cranpose-ui-graphics",
         "dependencies": [USED]}
    ]
}"#;

#[test]
fn a_dev_dependency_with_a_version_is_published_first() {
    let metadata = DEV_DEPENDENCY_METADATA
        .replace("REQ", "^0.1.0")
        .replace("USED", "");

    let order = resolve_publish_order(&metadata).expect("the order resolves");

    assert_eq!(
        order,
        vec![
            "cranpose-ui-graphics".to_owned(),
            "cranpose-gl-templates".to_owned()
        ]
    );
}

#[test]
fn only_a_path_dev_dependency_may_close_a_cycle() {
    let cycle = DEV_DEPENDENCY_METADATA.replace(
        "USED",
        r#"{"name": "cranpose-gl-templates", "kind": null, "req": "^0.1.0"}"#,
    );

    let order = resolve_publish_order(&cycle.replace("REQ", "*")).expect("the order resolves");
    let error = resolve_publish_order(&cycle.replace("REQ", "^0.1.0"))
        .expect_err("the registry can serve neither crate first");

    assert_eq!(
        order,
        vec![
            "cranpose-gl-templates".to_owned(),
            "cranpose-ui-graphics".to_owned()
        ]
    );
    assert!(error.contains("cranpose-gl-templates"), "{error}");
}

// The failures of a workspace that requires the fork `cranpose-wgpu` 31.0.2 by
// `of_workspace`, which requires the fork `cranpose-wgpu-hal` 31.0.1 by `of_fork`.
fn fork_requirement_failures(of_workspace: &str, of_fork: &str) -> Vec<String> {
    let root = unique_temp_dir();
    let write = |place: &str, manifest: String| {
        let path = root.join(place);
        fs::create_dir_all(path.parent().expect("a manifest has a directory"))
            .expect("create the directory");
        fs::write(path, manifest).expect("write the manifest");
    };
    write(
        "Cargo.toml",
        format!(
            "[workspace]\nmembers = [\"crates/a\"]\n\n[workspace.dependencies]\n\
             wgpu = {{ package = \"cranpose-wgpu\", version = \"{of_workspace}\" }}\n\
             log = \"0.4\"\n"
        ),
    );
    write(
        "crates/a/Cargo.toml",
        "[package]\nname = \"a\"\n\n[dependencies]\nwgpu.workspace = true\n\n\
         [dev-dependencies]\n\
         hal = { package = \"cranpose-wgpu-hal\", path = \"../../forks/wgpu/wgpu-hal\" }\n"
            .to_owned(),
    );
    write(
        "forks/wgpu/wgpu/Cargo.toml",
        format!(
            "[package]\nname = \"cranpose-wgpu\"\nversion = \"31.0.2\"\n\n\
             [target.'cfg(unix)'.dependencies.hal]\npackage = \"cranpose-wgpu-hal\"\n\
             path = \"../wgpu-hal\"\nversion = \"{of_fork}\"\n"
        ),
    );
    write(
        "forks/wgpu/wgpu-hal/Cargo.toml",
        "[package]\nname = \"cranpose-wgpu-hal\"\nversion = \"31.0.1\"\n".to_owned(),
    );
    let manifest = load_toml(&root.join("Cargo.toml")).expect("the root manifest parses");
    let mut failures = Vec::new();
    check_fork_requirements(&root, &manifest, &mut failures).expect("the manifests parse");
    failures
}

#[test]
fn a_requirement_on_a_fork_is_exact() {
    assert_eq!(
        fork_requirement_failures("=31.0.2", "=31.0.1"),
        Vec::<String>::new()
    );
    assert_eq!(
        fork_requirement_failures("31.0.2", "=31.0.0"),
        [
            "Cargo.toml requires cranpose-wgpu 31.0.2, expected =31.0.2",
            "forks/wgpu/wgpu/Cargo.toml requires cranpose-wgpu-hal =31.0.0, expected =31.0.1",
        ]
    );
}
