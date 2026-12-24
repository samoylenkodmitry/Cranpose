use crate::Error;

const OPEN: &str = "<script data-cranpose-early>\n";
const CLOSE: &str = "</script>\n";

/// Makes a page ask for its module while the browser still reads its document.
///
/// `document` is the text of the page. `module` is the path of the module from
/// the page's folder, such as `pkg/app_bg.wasm`. `links` is the path of the
/// WebGL programs of the first screen, where the build wrote that file.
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
/// The script asks for `links` too where the page will draw on WebGL. A browser
/// without `navigator.gpu` tells that at once. Chrome has `navigator.gpu` and no
/// WebGPU adapter on Android before version 12. In a first start there the script
/// asks for an adapter and hands the answer to the page, which asks for none of
/// its own. It asks for `links` once no adapter came. Any other browser that has
/// `navigator.gpu` gets the request for the module alone.
///
/// # Errors
///
/// [`Error::Document`] for a document that may load another module or none. Its
/// scripts import no script of that module by name, or they work out a name as
/// they run, or the document names another module. Such a document has to stay as
/// it is. A document that already has the script gets the same text again.
pub fn request_early(document: &str, module: &str, links: Option<&str>) -> Result<String, Error> {
    let script = module
        .strip_suffix("_bg.wasm")
        .filter(|name| is_plain(name))
        .map(|name| format!("{name}.js"))
        .ok_or(Error::Document("the module has no name of wasm-bindgen"))?;
    let document = without_request(document);
    let place = first_load(&document)?;
    if !names_one_module(&document, module) {
        return Err(Error::Document("it names another module"));
    }
    if !imports_one_script(&document, &script)? {
        return Err(Error::Document("no script in it imports the module"));
    }
    // The entry `adapter` among the files that the script asked for keeps its
    // `fetch` in place until it knows whether to ask for `links`.
    let ask_for_links = match links {
        Some(links) if is_plain(links) => {
            include_str!("request_links.js").replace("LINKS_FILE", links)
        }
        Some(_) => {
            return Err(Error::Document(
                "the file of its programs has no plain name",
            ));
        }
        None => String::new(),
    };
    let request = include_str!("request_early.js")
        .replace("    ASK_FOR_LINKS;\n", &ask_for_links)
        .replace("MODULE_FILE", module)
        .replace("SCRIPT_FILE", &script);
    let (before, after) = document.split_at(place);
    Ok([before, OPEN, &request, CLOSE, after].concat())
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

// Whether each module that `document` names is `module`.
fn names_one_module(document: &str, module: &str) -> bool {
    let name = module.strip_suffix(".wasm").unwrap_or(module);
    let mut rest = document;
    while let Some((before, after)) = rest.split_once(".wasm") {
        if !before.ends_with(name) || after.starts_with(['?', '#']) {
            return false;
        }
        rest = after;
    }
    true
}

// Whether the scripts of `document` import `script`. An import whose name the
// page works out as it runs may load any module.
fn imports_one_script(document: &str, script: &str) -> Result<bool, Error> {
    let in_name = |c: char| c.is_alphanumeric() || "_$.".contains(c);
    let mut found = false;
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
        if name.strip_prefix("./").unwrap_or(name) == script {
            found = true;
        } else if argument.is_some() {
            return Err(Error::Document("a script in it chooses what it imports"));
        }
    }
    Ok(found)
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
