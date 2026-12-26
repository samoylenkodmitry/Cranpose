use crate::Error;

const OPEN: &str = "<script data-cranpose-early>\n";
const CLOSE: &str = "</script>\n";

/// What a new build does with the names of a page's files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileNames {
    /// It writes other bytes under the same names. The browser asks the server
    /// whether its copy of a file is still the one.
    Fixed,
    /// It gives each file another name, such as one with a hash of its content.
    /// The browser takes its copy of a file without a question.
    PerBuild,
}

/// The modules that a page may load, each as its path from the page's folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageModules<'a> {
    /// The module that draws on WebGPU or WebGL, such as `pkg/app_bg.wasm`. A
    /// page with one module names it here.
    pub gpu: &'a str,
    /// A second module that draws without a GPU. The page loads it with
    /// `?backend=cpu` and in a browser that gives neither a WebGPU adapter nor a
    /// WebGL 2 context.
    pub cpu: Option<&'a str>,
    /// Whether the names of the modules, their scripts and the files of the first
    /// screen stay the same from build to build.
    pub names: FileNames,
}

/// The files of a page's first screen that a build wrote beside its module,
/// each as its path from the page's folder.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FirstScreenFiles<'a> {
    /// The programs of a page that draws on WebGL, `first_screen_glsl.txt`.
    pub programs: Option<&'a str>,
    /// The pipelines of a page that draws on WebGPU,
    /// `first_screen_webgpu.json`.
    pub pipelines: Option<&'a str>,
}

/// Makes a page ask for its module while the browser still reads its document.
///
/// `document` is the text of the page. `modules` are those that it loads. `files`
/// are those of the first screen, where the build wrote them.
///
/// Without this step the browser first loads the document, then the script that
/// wasm-bindgen wrote beside the module. That script asks for the module as it
/// runs.
///
/// The document gets a script ahead of all else that it loads. The script asks
/// for the module with an ordinary `fetch`. The page's own `fetch` of the same
/// file takes the answer, so the browser loads the module once and the page's way
/// of loading it stays. Chrome compiles a module again at each visit when a
/// `preload` link loaded it, so the script takes no such link. When the early
/// request fails, the page's own request goes to the server. A browser that knows
/// no WebAssembly, or neither WebGPU nor WebGL 2, gets no early request. A page
/// whose policy forbids inline scripts loads the module as before.
///
/// A page with a second module asks early for the one that it will load, with
/// `?backend=cpu` and in a browser that knows neither WebGPU nor WebGL 2 for the
/// second. When the page asks for the second one after all, the request for the
/// first ends.
///
/// A browser may keep the document longer than its server keeps the files that
/// the document names. When the server gives no module or no script, the script
/// reads the document again past the browser's cache. A document that names other
/// modules replaces the page, once for each build that is gone. The page's own
/// `fetch` of the module gets its answer after that. A page that shows an error
/// of its own when an `import()` fails first awaits
/// `globalThis.__cranposeNewerPage?.()`. That promise settles once no newer page
/// is there.
///
/// The script asks for the programs too where the page will draw on WebGL. A browser
/// without `navigator.gpu` tells that at once. Chrome has `navigator.gpu` and no
/// WebGPU adapter on Android before version 12. In a first start there the script
/// asks for an adapter and hands the answer to the page, which asks for none of
/// its own. It asks for the programs once no adapter came. Any other browser that
/// has `navigator.gpu` gets no request for them.
///
/// The script asks for the pipelines where the page may draw on WebGPU and never
/// compiled its first screen before. A later start finds them in the browser's
/// cache and does not read the file.
///
/// # Errors
///
/// [`Error::Document`] for a document that may load another module, or not all
/// of `modules`. Its scripts import no script of such a module by name, or they
/// work out a name as they run, or the document names another module. Such a
/// document has to stay as it is. A document that already has the script gets the
/// same text again.
pub fn request_early(
    document: &str,
    modules: PageModules<'_>,
    files: FirstScreenFiles<'_>,
) -> Result<String, Error> {
    let paths: Vec<&str> = [modules.gpu].into_iter().chain(modules.cpu).collect();
    let scripts = paths
        .iter()
        .map(|module| script_of(module))
        .collect::<Option<Vec<String>>>()
        .ok_or(Error::Document("the module has no name of wasm-bindgen"))?;
    let document = without_request(document);
    let place = first_load(&document)?;
    if !names_only(&document, &paths) {
        return Err(Error::Document("it names another module"));
    }
    if !imports_all(&document, &scripts)? {
        return Err(Error::Document("no script in it imports the module"));
    }
    // The entry `adapter` among the files that the script asked for keeps its
    // `fetch` in place until it knows whether to ask for the programs.
    let asks = [
        (
            files.programs,
            include_str!("request_links.js"),
            "LINKS_FILE",
        ),
        (
            files.pipelines,
            include_str!("request_pipelines.js"),
            "PIPELINES_FILE",
        ),
    ];
    let mut ask_for_files = String::new();
    for (file, ask, name) in asks {
        let Some(file) = file else { continue };
        if !is_plain(file) {
            return Err(Error::Document(
                "a file of its first screen has no plain name",
            ));
        }
        ask_for_files.push_str(&ask.replace(name, file));
    }
    let cpu = modules
        .cpu
        .map_or_else(|| "null".to_owned(), |module| format!("\"{module}\""));
    let cache = match modules.names {
        FileNames::Fixed => "default",
        FileNames::PerBuild => "force-cache",
    };
    let request = include_str!("request_early.js")
        .replace("    ASK_FOR_FILES;\n", &ask_for_files)
        .replace("CPU_FILE", &cpu)
        .replace("CACHE_MODE", cache)
        .replace("MODULE_FILE", modules.gpu);
    let request: String = request
        .split_inclusive('\n')
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect();
    let (before, after) = document.split_at(place);
    Ok([before, OPEN, &request, CLOSE, after].concat())
}

// The script that wasm-bindgen wrote beside `module`.
fn script_of(module: &str) -> Option<String> {
    let name = module.strip_suffix("_bg.wasm")?;
    is_plain(name).then(|| format!("{name}.js"))
}

// Whether the script can hold the path `name` between quotes.
fn is_plain(name: &str) -> bool {
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
}

// `document` without the script of an earlier run.
fn without_request(document: &str) -> String {
    let cut = document.split_once(OPEN).and_then(|(before, rest)| {
        let (_, after) = rest.split_once(CLOSE)?;
        Some([before, after].concat())
    });
    cut.unwrap_or_else(|| document.to_owned())
}

// Where the first element stands that loads or shows something. The elements
// ahead of it, such as the page's encoding, have to stay the first ones.
fn first_load(document: &str) -> Result<usize, Error> {
    const LOADS: [&str; 6] = ["title", "link", "style", "script", "/head", "body"];
    let lower = document.to_ascii_lowercase();
    let mut tags = lower.split('<');
    let mut at = tags.next().map_or(0, str::len);
    let mut place = None;
    let mut in_comment = false;
    for tag in tags {
        if in_comment || tag.starts_with("!--") {
            in_comment = !tag.contains("-->");
        } else if tag.starts_with("base") {
            return Err(Error::Document("its links start from a base of its own"));
        } else if place.is_none() && LOADS.iter().any(|name| tag.starts_with(name)) {
            place = Some(at);
        }
        at += 1 + tag.len();
    }
    if in_comment {
        return Err(Error::Document("a comment in it has no end"));
    }
    place.ok_or(Error::Document("it has no head"))
}

// Whether each module that `document` names is one of `modules`.
fn names_only(document: &str, modules: &[&str]) -> bool {
    let mut rest = document;
    while let Some((before, after)) = rest.split_once(".wasm") {
        let known = modules.iter().any(|module| {
            let name = module.strip_suffix(".wasm").unwrap_or(module);
            before.ends_with(name)
        });
        if !known || after.starts_with(['?', '#']) {
            return false;
        }
        rest = after;
    }
    true
}

// Whether the scripts of `document` import each of `scripts`. An import whose
// name the page works out as it runs may load any module.
fn imports_all(document: &str, scripts: &[String]) -> Result<bool, Error> {
    let in_name = |c: char| c.is_alphanumeric() || "_$.".contains(c);
    let mut missing: Vec<&str> = scripts.iter().map(String::as_str).collect();
    let mut rest = document;
    while let Some((before, after)) = rest.split_once("import") {
        rest = after;
        if before.ends_with(in_name) || after.starts_with(in_name) {
            continue;
        }
        let argument = after.trim_start().strip_prefix('(').map(str::trim_start);
        let name = match argument {
            Some(argument) => match quoted(argument) {
                Some((name, after)) if after.trim_start().starts_with(')') => name,
                _ => return Err(Error::Document("a script in it chooses what it imports")),
            },
            None => match quoted(after.trim_start_matches(|c| !is_quote(c))) {
                Some((name, _)) => name,
                None => continue,
            },
        };
        let name = name.strip_prefix("./").unwrap_or(name);
        if scripts.iter().any(|script| script == name) {
            missing.retain(|script| *script != name);
        } else if argument.is_some() {
            return Err(Error::Document("a script in it chooses what it imports"));
        }
    }
    Ok(missing.is_empty())
}

// The text between the quotes at the start of `text`, with what follows it.
fn quoted(text: &str) -> Option<(&str, &str)> {
    let mut rest = text.chars();
    let quote = rest.next().filter(|c| is_quote(*c))?;
    rest.as_str().split_once(quote)
}

fn is_quote(c: char) -> bool {
    matches!(c, '"' | '\'')
}
