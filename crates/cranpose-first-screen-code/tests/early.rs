// The page's document that asks for its module early. `web-boot-check` opens
// such a page in Chrome.

use std::{fs, path::Path, process::Command};

use cranpose_first_screen_code::{Error, request_early};

const MODULE: &str = "pkg/app_bg.wasm";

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
            let early = request_early(&document, MODULE).expect("a page that loads one module");
            let request = early
                .find("<script data-cranpose-early>")
                .expect("the request");
            let end = request + early[request..].find("</script>\n").expect("its end") + 10;
            assert_eq!([&early[..request], &early[end..]].concat(), document);
            let shown = head.replace("<!-- <script> -->", "");
            assert!(early[end..].starts_with(&shown), "{early}");
            assert!(early[..request].contains("charset"));
            assert!(early[request..end].contains("\"pkg/app_bg.wasm\""));
            assert!(early[request..end].contains("\"pkg/app.js\""));

            assert_eq!(request_early(&early, MODULE).expect("a second run"), early);
        }
    }
}

#[test]
fn a_request_for_a_module_of_an_earlier_build_goes() {
    let old = request_early(
        &page("", "import init from './pkg/old.js';"),
        "pkg/old_bg.wasm",
    )
    .expect("the earlier build");
    let renamed = old.replace("from './pkg/old.js'", "from './pkg/app.js'");
    let early = request_early(&renamed, MODULE).expect("the renamed module");
    assert_eq!(
        early,
        request_early(&page("", "import init from './pkg/app.js';"), MODULE).expect("a new page")
    );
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
        let error = request_early(&document, MODULE).expect_err(&document);
        assert!(matches!(error, Error::Document(_)));
        assert!(error.to_string().contains(reason), "{error}: {document}");
    }
    let error = request_early(&page("", INIT), "pkg/app\"_bg.wasm").expect_err("a quote");
    assert!(error.to_string().contains("name"), "{error}");
}

fn early(document: &Path, module: &Path) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_cranpose-first-screen-code"))
        .arg("early")
        .args([document, module])
        .output()
        .expect("the program runs")
}

#[test]
fn a_build_that_cannot_read_a_document_goes_on() {
    let site = tempfile::tempdir().expect("a folder");
    let document = site.path().join("index.html");
    let module = site.path().join("pkg/app_bg.wasm");
    fs::write(&document, page("", INIT)).expect("the page");
    let done = early(&document, &module);
    assert!(done.status.success());
    let asks = fs::read_to_string(&document).expect("the page");
    assert_eq!(
        asks,
        request_early(&page("", INIT), MODULE).expect("a page")
    );

    let chooses = page("", "import(bundle.href);");
    fs::write(&document, &chooses).expect("the page");
    let done = early(&document, &module);
    assert!(done.status.success());
    let told = String::from_utf8(done.stdout).expect("text");
    assert_eq!(told.lines().count(), 1, "{told}");
    assert!(told.contains("stays as it is"), "{told}");
    assert_eq!(fs::read_to_string(&document).expect("the page"), chooses);
}
