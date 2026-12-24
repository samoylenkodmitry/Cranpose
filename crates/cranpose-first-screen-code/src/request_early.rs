use crate::Error;

const OPEN: &str = "<script data-cranpose-early>\n";
const CLOSE: &str = "</script>\n";

/// Makes a page ask for its module while the browser still reads its document.
///
/// `document` is the text of the page. `module` is the path of the module from
/// the page's folder, such as `pkg/app_bg.wasm`. Without this step the browser
/// first loads the document, then the script that wasm-bindgen wrote beside the
/// module. That script asks for the module as it runs.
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
/// # Errors
///
/// [`Error::Document`] for a document that may load another module or none. Its
/// scripts import no script of that module by name, or they work out a name as
/// they run, or the document names another module. Such a document has to stay as
/// it is. A document that already has the script gets the same text again.
pub fn request_early(document: &str, module: &str) -> Result<String, Error> {
    let script = module
        .strip_suffix("_bg.wasm")
        .filter(|name| {
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
        })
        .map(|name| format!("{name}.js"))
        .ok_or(Error::Document("the module has no name of wasm-bindgen"))?;
    let document = without_request(document);
    let place = first_load(&document)?;
    let names_module = |(at, end): (usize, &str)| {
        let after = at + end.len();
        document[..after].ends_with(module) && !document[after..].starts_with(['?', '#'])
    };
    if !document.match_indices(".wasm").all(names_module) {
        return Err(Error::Document("it names another module"));
    }
    if !imports_one_script(&document, &script)? {
        return Err(Error::Document("no script in it imports the module"));
    }
    let request = include_str!("request_early.js")
        .replace("MODULE_FILE", module)
        .replace("SCRIPT_FILE", &script);
    let (before, after) = document.split_at(place);
    Ok([before, OPEN, &request, CLOSE, after].concat())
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
    let lower = document.to_ascii_lowercase();
    let mut at = 0;
    let mut place = None;
    while let Some(tag) = lower[at..].find('<') {
        at += tag;
        let rest = &lower[at..];
        if rest.starts_with("<!--") {
            let end = rest
                .find("-->")
                .ok_or(Error::Document("a comment in it has no end"))?;
            at += end;
            continue;
        }
        if rest.starts_with("<base") {
            return Err(Error::Document("its links start from a base of its own"));
        }
        let loads = ["<title", "<link", "<style", "<script", "</head", "<body"];
        if place.is_none() && loads.iter().any(|name| rest.starts_with(name)) {
            place = Some(at);
        }
        at += 1;
    }
    place.ok_or(Error::Document("it has no head"))
}

// Whether the scripts of `document` import `script`. An import whose name the
// page works out as it runs may load any module.
fn imports_one_script(document: &str, script: &str) -> Result<bool, Error> {
    let mut found = false;
    for (at, word) in document.match_indices("import") {
        let in_name = |c: char| c.is_alphanumeric() || "_$.".contains(c);
        let rest = &document[at + word.len()..];
        if document[..at].ends_with(in_name) || rest.starts_with(in_name) {
            continue;
        }
        let argument = rest.trim_start().strip_prefix('(').map(str::trim_start);
        let name = match argument {
            Some(argument) => match quoted(argument) {
                Some((name, after)) if after.trim_start().starts_with(')') => name,
                _ => return Err(Error::Document("a script in it chooses what it imports")),
            },
            None => match rest
                .find(['"', '\''])
                .and_then(|quote| quoted(&rest[quote..]))
            {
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
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    text[1..].split_once(quote)
}
