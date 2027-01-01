use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

use serde_json::Value;

static NEXT_TEST_DIR_ID: AtomicU64 = AtomicU64::new(0);

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("desktop demo should live under workspace/apps")
        .to_path_buf()
}

fn unique_test_root(workspace_root: &Path) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system time should follow the Unix epoch")
        .as_nanos();
    let seq = NEXT_TEST_DIR_ID.fetch_add(1, Ordering::Relaxed);
    workspace_root.join(format!(
        "target/test-output/web-release-bundle-{}-{nonce}-{seq}",
        std::process::id()
    ))
}

fn write_fixture(package_dir: &Path, wasm: &[u8]) {
    fs::create_dir_all(package_dir).expect("fixture package directory should be created");
    fs::write(
        package_dir.join("desktop_app.js"),
        "export default async function init() {}\n",
    )
    .expect("fixture JavaScript should be written");
    fs::write(package_dir.join("desktop_app_bg.wasm"), wasm)
        .expect("fixture WASM should be written");
}

fn package_site(script: &Path, output: &Path, package_dir: &Path, index: &Path) -> Value {
    // The script runs a tool through `cargo run`, which on macOS writes the tool
    // anew each time. The system ends a tool that starts while another test
    // writes it.
    let turn = fs::File::create(output.with_file_name("../package-web.lock"))
        .expect("a file for the tests of the script");
    turn.lock().expect("a turn with the script");
    let result = Command::new(script)
        .args([output, package_dir, index])
        .output()
        .expect("web packaging script should run");
    assert!(
        result.status.success(),
        "web packaging failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );

    let manifest = fs::read(output.join("asset-manifest.json"))
        .expect("packaged site should contain an asset manifest");
    serde_json::from_slice(&manifest).expect("asset manifest should be valid JSON")
}

#[test]
fn release_assets_are_content_addressed_as_one_consistent_bundle() {
    let workspace_root = workspace_root();
    let test_root = unique_test_root(&workspace_root);
    let package_dir = test_root.join("pkg");
    let index = test_root.join("index.html");
    fs::create_dir_all(&test_root).expect("test output root should be created");
    fs::write(&index, "<!doctype html><title>fixture</title>\n")
        .expect("fixture index should be written");

    let script = workspace_root.join("apps/desktop-demo/package-web.sh");
    write_fixture(&package_dir, b"wasm-one");
    let first_output = test_root.join("site-one");
    let first_manifest = package_site(&script, &first_output, &package_dir, &index);

    write_fixture(&package_dir, b"wasm-two");
    let second_output = test_root.join("site-two");
    let second_manifest = package_site(&script, &second_output, &package_dir, &index);

    let first_module = first_manifest["module"]
        .as_str()
        .expect("manifest module should be a string");
    let second_module = second_manifest["module"]
        .as_str()
        .expect("manifest module should be a string");
    assert_ne!(
        first_module, second_module,
        "changing either half of a release bundle must change its asset URL"
    );
    assert!(
        first_output.join(first_module).is_file(),
        "first manifest must address its matching JavaScript"
    );
    assert!(
        second_output.join(second_module).is_file(),
        "second manifest must address its matching JavaScript"
    );

    for (output, manifest) in [
        (&first_output, &first_manifest),
        (&second_output, &second_manifest),
    ] {
        let module = Path::new(
            manifest["module"]
                .as_str()
                .expect("manifest module should be a string"),
        );
        let wasm = Path::new(
            manifest["wasm"]
                .as_str()
                .expect("manifest WASM should be a string"),
        );
        assert_eq!(
            module.parent(),
            wasm.parent(),
            "JavaScript and WASM must be published in one content-addressed directory"
        );
        assert!(output.join(wasm).is_file(), "manifest WASM must exist");
    }
}

#[test]
fn javascript_snippets_are_published_and_change_the_bundle_url() {
    let workspace_root = workspace_root();
    let test_root = unique_test_root(&workspace_root);
    let package_dir = test_root.join("pkg");
    write_fixture(&package_dir, b"wasm");
    let snippet = Path::new("snippets/cranpose-services/src/file_picker/web_folder.mjs");
    fs::create_dir_all(package_dir.join(snippet).parent().unwrap()).unwrap();
    fs::write(
        package_dir.join("desktop_app.js"),
        format!("export {{ folderName }} from './{}';\n", snippet.display()),
    )
    .unwrap();
    let script = workspace_root.join("apps/desktop-demo/package-web.sh");
    let index = workspace_root.join("apps/desktop-demo/index.html");
    let mut previous_module = None;
    for (version, source) in [
        "export const folderName = () => 'first';\n",
        "export const folderName = () => 'second';\n",
    ]
    .into_iter()
    .enumerate()
    {
        fs::write(package_dir.join(snippet), source).unwrap();
        let output = test_root.join(format!("site-{version}"));
        let manifest = package_site(&script, &output, &package_dir, &index);
        let module = manifest["module"].as_str().unwrap();
        let published = output.join(module).parent().unwrap().join(snippet);
        assert_eq!(fs::read_to_string(published).unwrap(), source);
        if let Some(previous) = previous_module {
            assert_ne!(
                previous, module,
                "snippet changes must invalidate cached bundles"
            );
        }
        previous_module = Some(module.to_owned());
    }
}

// `web-boot-check` opens such a page in Chrome.
#[test]
fn the_packaged_page_names_the_files_of_its_own_bundles() {
    let workspace_root = workspace_root();
    let test_root = unique_test_root(&workspace_root);
    let package_dir = test_root.join("pkg");
    let script = workspace_root.join("apps/desktop-demo/package-web.sh");
    let index = workspace_root.join("apps/desktop-demo/index.html");
    write_fixture(&package_dir, b"gpu-wasm");
    for with_cpu in [false, true] {
        if with_cpu {
            write_fixture(&package_dir.join("cpu"), b"cpu-wasm");
        }
        let output = test_root.join(format!("site-{with_cpu}"));
        let manifest = package_site(&script, &output, &package_dir, &index);
        let page =
            fs::read_to_string(output.join("index.html")).expect("packaged page should exist");
        let (early, own) = page
            .split_once("<script data-cranpose-early>")
            .and_then(|(_, rest)| rest.split_once("</script>"))
            .expect("the packaged page asks for its module early");
        let quoted = |text: &str, quote: char, folders: [&str; 2]| -> Vec<String> {
            text.split(quote)
                .filter(|word| folders.iter().any(|folder| word.starts_with(folder)))
                .map(str::to_owned)
                .collect()
        };
        let bundle = |files: [&str; 2]| {
            files.map(|file| {
                manifest[file]
                    .as_str()
                    .expect("a file of the bundle")
                    .to_owned()
            })
        };
        let mut files = bundle(["module", "wasm"]).to_vec();
        if with_cpu {
            files.extend(bundle(["cpu_module", "cpu_wasm"]));
        }
        let named: Vec<String> = files.iter().map(|file| format!("./{file}")).collect();
        assert_eq!(quoted(own, '\'', ["./assets/", "./pkg/"]), named);
        let asks: BTreeSet<String> = quoted(early, '"', ["assets/", "force-cache"])
            .into_iter()
            .collect();
        let modules = files.into_iter().skip(1).step_by(2);
        assert_eq!(asks, modules.chain(["force-cache".to_owned()]).collect());
    }
}

#[test]
fn a_new_file_of_the_first_screen_changes_the_bundle_url() {
    let workspace_root = workspace_root();
    let test_root = unique_test_root(&workspace_root);
    let package_dir = test_root.join("pkg");
    let script = workspace_root.join("apps/desktop-demo/package-web.sh");
    let index = workspace_root.join("apps/desktop-demo/index.html");
    write_fixture(&package_dir, b"wasm");
    let mut modules = BTreeSet::new();
    for (file, text) in [
        ("first_screen_glsl.txt", "one"),
        ("first_screen_webgpu.json", "{}"),
        ("first_screen_webgpu.json", "{\"pipelines\":[]}"),
    ] {
        fs::write(package_dir.join(file), text).expect("a file of the first screen");
        let output = test_root.join(format!("site-{}", modules.len()));
        let manifest = package_site(&script, &output, &package_dir, &index);
        let module = manifest["module"].to_string();
        assert!(modules.insert(module), "{file} is new");
    }
}

#[test]
fn the_packaged_site_serves_every_icon_its_page_links() {
    let workspace_root = workspace_root();
    let test_root = unique_test_root(&workspace_root);
    let package_dir = test_root.join("pkg");
    write_fixture(&package_dir, b"wasm");
    let output = test_root.join("site");
    package_site(
        &workspace_root.join("apps/desktop-demo/package-web.sh"),
        &output,
        &package_dir,
        &workspace_root.join("apps/desktop-demo/index.html"),
    );

    let page = fs::read_to_string(output.join("index.html")).expect("packaged page should exist");
    let icons: Vec<&str> = page
        .split("<link ")
        .skip(1)
        .filter(|tag| {
            tag.starts_with("rel=\"icon\"") || tag.starts_with("rel=\"apple-touch-icon\"")
        })
        .filter_map(|tag| tag.split("href=\"").nth(1)?.split('"').next())
        .collect();
    assert_eq!(
        icons,
        ["favicon.svg", "apple-touch-icon.png"],
        "the page links the favicon and the home screen icon"
    );
    for icon in icons {
        assert!(
            output.join(icon).is_file(),
            "the site must serve the icon `{icon}` its page links"
        );
    }
    for clip in [
        "assets/video/feed_clip_1.mp4",
        "assets/video/feed_clip_2.mp4",
        "assets/video/feed_clip_3.mp4",
    ] {
        assert!(
            output.join(clip).is_file(),
            "the site must serve the built-in offline video clip `{clip}`"
        );
    }
}

#[test]
fn browser_boot_surface_shows_the_state_of_the_start() {
    let workspace_root = workspace_root();
    let index = fs::read_to_string(workspace_root.join("apps/desktop-demo/index.html"))
        .expect("desktop demo index should be readable");
    let workflow = fs::read_to_string(workspace_root.join(".github/workflows/deploy-pages.yml"))
        .expect("Pages workflow should be readable");

    for required in [
        "id=\"boot-surface\"",
        "role=\"status\"",
        "errorMessage.textContent",
    ] {
        assert!(
            index.contains(required),
            "browser boot surface must contain `{required}`"
        );
    }
    for removed_marketing_shell in [
        "Jetpack Compose-inspired UI framework for Rust",
        "Powered by Rust",
        "Full demo with interactive examples",
        "class=\"links\"",
        "errorDiv.innerHTML",
    ] {
        assert!(
            !index.contains(removed_marketing_shell),
            "full-screen WASM boot must not retain `{removed_marketing_shell}`"
        );
    }
    assert!(
        workflow.contains("apps/desktop-demo/package-web.sh")
            && workflow.contains("CRANPOSE_PAGES_SITE_ROOT")
            && workflow.contains("path: ${{ env.CRANPOSE_PAGES_SITE_ROOT }}"),
        "Pages must upload the content-addressed packaged site from a unique runner path"
    );
}

#[test]
fn cpu_fallback_bundle_is_content_addressed_separately() {
    let workspace_root = workspace_root();
    let test_root = unique_test_root(&workspace_root);
    let package_dir = test_root.join("pkg");
    let cpu_dir = package_dir.join("cpu");
    let index = test_root.join("index.html");
    fs::create_dir_all(&test_root).expect("test output root should be created");
    fs::write(&index, "<!doctype html><title>fixture</title>\n")
        .expect("fixture index should be written");

    let script = workspace_root.join("apps/desktop-demo/package-web.sh");
    write_fixture(&package_dir, b"gpu-wasm");
    write_fixture(&cpu_dir, b"cpu-wasm-one");
    let first_output = test_root.join("site-one");
    let first_manifest = package_site(&script, &first_output, &package_dir, &index);

    write_fixture(&cpu_dir, b"cpu-wasm-two");
    let second_output = test_root.join("site-two");
    let second_manifest = package_site(&script, &second_output, &package_dir, &index);

    assert_eq!(
        first_manifest["module"], second_manifest["module"],
        "changing only the CPU fallback must not bust the GPU bundle URL"
    );
    let first_cpu = first_manifest["cpu_module"]
        .as_str()
        .expect("manifest cpu_module should be a string");
    let second_cpu = second_manifest["cpu_module"]
        .as_str()
        .expect("manifest cpu_module should be a string");
    assert_ne!(
        first_cpu, second_cpu,
        "changing the CPU fallback must invalidate its content-addressed URL"
    );
    for (output, manifest) in [
        (&first_output, &first_manifest),
        (&second_output, &second_manifest),
    ] {
        let cpu_module = Path::new(manifest["cpu_module"].as_str().unwrap());
        let cpu_wasm = Path::new(manifest["cpu_wasm"].as_str().unwrap());
        assert_eq!(cpu_module.parent(), cpu_wasm.parent());
        assert!(output.join(cpu_module).is_file());
        assert!(output.join(cpu_wasm).is_file());
    }
}
