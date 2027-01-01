// The page's document that asks for its module early. `web-isolated-check` opens
// such a page in Chrome.

use std::{fs, path::Path, process::Command};

use cranpose_first_screen_code::{Error, FileNames, FirstScreenFiles, PageModules, request_early};

const MODULE: PageModules = only("pkg/app_bg.wasm");
const LINKS: &str = "pkg/first_screen_glsl.txt";
const PIPELINES: &str = "pkg/first_screen_webgpu.json";

const NO_FILES: FirstScreenFiles = FirstScreenFiles {
    programs: None,
    pipelines: None,
};
const PROGRAMS: FirstScreenFiles = FirstScreenFiles {
    programs: Some(LINKS),
    pipelines: None,
};
const BOTH: FirstScreenFiles = FirstScreenFiles {
    programs: Some(LINKS),
    pipelines: Some(PIPELINES),
};

const fn only(module: &str) -> PageModules<'_> {
    PageModules {
        gpu: module,
        cpu: None,
        names: FileNames::Fixed,
    }
}

fn page(head: &str, script: &str) -> String {
    format!(
        "<!doctype html>\n<html><head>\n<meta charset=\"utf-8\">\n{head}</head><body>\n<script type=\"module\">\n{script}\n</script></body></html>\n"
    )
}

const INIT: &str = "import init, { run_app } from './pkg/app.js';\nawait init();\nawait run_app();";

#[test]
fn a_page_asks_for_its_module_ahead_of_all_else_that_it_loads() {
    for head in [
        "",
        "<title>App</title>\n",
        "<!-- <script> --><link rel=\"icon\" href=\"icon.svg\">\n",
        "<STYLE>body { margin: 0 }</STYLE><title>App</title>\n",
        "<script src=\"slow.js\"></script>\n",
    ] {
        for script in [
            INIT,
            "import init from \"./pkg/app.js\";\nawait init({ module_or_path: './pkg/app_bg.wasm' });",
            "const app = await import( \"./pkg/app.js\" );\nawait app.default();",
            "import { boot } from './boot.js';\nimport init from './pkg/app.js';\nboot(init, import.meta.url);",
        ] {
            let document = page(head, script);
            let early =
                request_early(&document, MODULE, NO_FILES).expect("a page that loads one module");
            let (before, rest) = early
                .split_once("<script data-cranpose-early>")
                .expect("the request");
            let (request, after) = rest.split_once("</script>\n").expect("its end");
            assert_eq!([before, after].concat(), document);
            let shown = head.replace("<!-- <script> -->", "");
            assert!(after.starts_with(&shown), "{early}");
            assert!(before.contains("charset"));
            assert!(request.contains("\"pkg/app_bg.wasm\""));

            assert_eq!(
                request_early(&early, MODULE, NO_FILES).expect("a second run"),
                early
            );
        }
    }
}

// `web-boot-check` opens such a page in Chrome, with an adapter and without.
#[test]
fn a_page_with_files_of_its_first_screen_asks_for_them_too() {
    let document = page("", INIT);
    let module_alone = request_early(&document, MODULE, NO_FILES).expect("the module");
    assert!(!module_alone.contains("requestAdapter"), "{module_alone}");
    let both = request_early(&document, MODULE, PROGRAMS).expect("both files");
    assert!(both.contains(&format!("ask(\"{LINKS}\")")), "{both}");
    assert!(both.contains("cachedNoWebGpu"), "{both}");
    assert_eq!(both.matches("requestAdapter").count(), 1);
    assert_eq!(
        request_early(&both, MODULE, PROGRAMS).expect("a second run"),
        both
    );
    assert_eq!(
        request_early(&both, MODULE, NO_FILES).expect("a build without the file"),
        module_alone
    );
    let quoted = FirstScreenFiles {
        programs: Some("pkg/a\"b.txt"),
        pipelines: None,
    };
    let error = request_early(&document, MODULE, quoted).expect_err("a quote");
    assert!(error.to_string().contains("name"), "{error}");

    let all = request_early(&document, MODULE, BOTH).expect("three files");
    assert!(all.contains("\"pkg/app_bg.wasm\""), "{all}");
    for file in [LINKS, PIPELINES] {
        assert!(all.contains(&format!("ask(\"{file}\")")), "{all}");
    }
    assert_eq!(all.matches("const backend").count(), 1, "{all}");
}

#[test]
fn a_request_for_a_module_of_an_earlier_build_goes() {
    let old = request_early(
        &page("", "import init from './pkg/old.js';"),
        only("pkg/old_bg.wasm"),
        NO_FILES,
    )
    .expect("the earlier build");
    let renamed = old.replace("from './pkg/old.js'", "from './pkg/app.js'");
    let early = request_early(&renamed, MODULE, NO_FILES).expect("the renamed module");
    assert_eq!(
        early,
        request_early(
            &page("", "import init from './pkg/app.js';"),
            MODULE,
            NO_FILES
        )
        .expect("a new page")
    );
}

// `web-boot-check` opens such a page in Chrome.
#[test]
fn a_page_with_a_module_for_browsers_without_a_gpu_names_both() {
    let choice = "gpu ? import('./pkg/app.js') : import('./pkg/cpu/app.js');";
    let document = page("", choice);
    let modules = PageModules {
        cpu: Some("pkg/cpu/app_bg.wasm"),
        names: FileNames::PerBuild,
        ..MODULE
    };
    let early = request_early(&document, modules, NO_FILES).expect("a page of two modules");
    for module in ["\"pkg/app_bg.wasm\"", "\"pkg/cpu/app_bg.wasm\""] {
        assert!(early.contains(module), "{early}");
    }
    assert!(early.contains("force-cache"), "{early}");
    let fixed = PageModules {
        names: FileNames::Fixed,
        ..modules
    };
    let asks = request_early(&document, fixed, NO_FILES).expect("fixed names");
    assert!(!asks.contains("force-cache"), "{asks}");

    let error = request_early(&page("", INIT), modules, NO_FILES).expect_err("one import");
    assert!(error.to_string().contains("no script"), "{error}");
}

#[test]
fn a_page_that_may_load_another_module_stays_as_it_is() {
    for (document, reason) in [
        (page("", "import('./main.js');"), "chooses"),
        (
            page("", "import(gpu ? './pkg/app.js' : './pkg/cpu/app.js');"),
            "chooses",
        ),
        (
            page(
                "",
                "gpu ? import('./pkg/app.js') : import('./pkg/cpu/app.js');",
            ),
            "chooses",
        ),
        (page("", "import(bundle.href);"), "chooses"),
        (
            page(
                "",
                "import init from './pkg/app.js';\nimport(`./${name}.js`);",
            ),
            "chooses",
        ),
        (
            page(
                "",
                "import init from './pkg/app.js';\ninit(simd ? 'pkg/simd.wasm' : 'pkg/app_bg.wasm');",
            ),
            "another module",
        ),
        (
            page(
                "",
                "import init from './pkg/app.js';\ninit('pkg/app_bg.wasm?v=2');",
            ),
            "another module",
        ),
        (
            page("", "import init from './pkg/app.js?v=2';"),
            "no script",
        ),
        (page("", "import { start } from './main.js';"), "no script"),
        (page("", "important('./pkg/app.js');"), "no script"),
        (page("<base href=\"/app/\">", INIT), "base"),
        (page("<!-- a note", INIT), "comment"),
        ("import init from './pkg/app.js';".into(), "no head"),
    ] {
        let error = request_early(&document, MODULE, NO_FILES).expect_err(&document);
        assert!(matches!(error, Error::Document(_)));
        assert!(error.to_string().contains(reason), "{error}: {document}");
    }
    let error =
        request_early(&page("", INIT), only("pkg/app\"_bg.wasm"), NO_FILES).expect_err("a quote");
    assert!(error.to_string().contains("name"), "{error}");
}

fn early(files: &[&Path]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cranpose-first-screen-code"))
        .arg("early")
        .args(files)
        .output()
        .expect("the program runs")
}

#[test]
fn a_build_that_cannot_read_a_document_goes_on() {
    let site = tempfile::tempdir().expect("a folder");
    let document = site.path().join("index.html");
    let module = site.path().join(MODULE.gpu);
    fs::write(&document, page("", INIT)).expect("the page");
    let done = early(&[&document, &module]);
    assert!(done.status.success());
    let asks = fs::read_to_string(&document).expect("the page");
    assert_eq!(
        asks,
        request_early(&page("", INIT), MODULE, NO_FILES).expect("a page")
    );

    let links = site.path().join(LINKS);
    assert!(early(&[&document, &module, &links]).status.success());
    assert_eq!(fs::read_to_string(&document).expect("the page"), asks);
    fs::create_dir(site.path().join("pkg")).expect("a folder");
    fs::write(&links, "").expect("the programs");
    assert!(early(&[&document, &module, &links]).status.success());
    assert_eq!(
        fs::read_to_string(&document).expect("the page"),
        request_early(&page("", INIT), MODULE, PROGRAMS).expect("a page")
    );

    let pipelines = site.path().join(PIPELINES);
    fs::write(&pipelines, "{}").expect("the pipelines");
    let done = early(&[&document, &module, &links, &pipelines]);
    assert!(done.status.success());
    assert_eq!(
        fs::read_to_string(&document).expect("the page"),
        request_early(&page("", INIT), MODULE, BOTH).expect("a page")
    );

    let chooses = page("", "import(bundle.href);");
    fs::write(&document, &chooses).expect("the page");
    let done = early(&[&document, &module]);
    assert!(done.status.success());
    let told = String::from_utf8(done.stdout).expect("text");
    assert_eq!(told.lines().count(), 1, "{told}");
    assert!(told.contains("stays as it is"), "{told}");
    assert_eq!(fs::read_to_string(&document).expect("the page"), chooses);
}
