//! Short names for the shaders that the renderer alone builds, in a page.
//!
//! A shader that an app may join keeps its names, and so does each word that
//! code looks for in a text (`shape_tables`). Every module goes through naga
//! after the change, so a name that a module misses fails the build.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use cranpose_gl_templates::{ShortNames, check_wgsl};

use crate::shape_tables::{STORAGE_TABLES, with_storage_tables};

/// Rewrites the files of `out/shaders` that the renderer's modules hold, and
/// writes the names to `out/shaders.names`.
pub(crate) fn shorten(out: &Path) -> Result<(), String> {
    println!("cargo::rerun-if-changed=src");
    println!("cargo::rerun-if-changed=build_support");
    let uses = shader_uses(Path::new("src"))?;
    let files = |renderer: bool| -> BTreeSet<&str> {
        let uses = uses.iter().filter(|found| found.renderer == renderer);
        uses.flat_map(|found| found.files.iter().map(String::as_str))
            .collect()
    };
    let shared = files(false);
    let folder = out.join("shaders");
    let mut texts = files(true)
        .into_iter()
        .map(|file| Ok((file, read(&folder.join(file))?)))
        .collect::<Result<BTreeMap<&str, String>, String>>()?;
    let (kept, short): (Vec<_>, Vec<_>) =
        texts.iter().partition(|(file, _)| shared.contains(**file));
    let looked_for = STORAGE_TABLES
        .iter()
        .flat_map(|&(uniform, storage)| [uniform, storage.unwrap_or_default()]);
    let names = ShortNames::of_wgsl(
        short.into_iter().map(|(_, text)| text.as_str()),
        kept.into_iter()
            .map(|(_, text)| text.as_str())
            .chain(looked_for),
    );
    for (file, text) in &mut texts {
        if !shared.contains(file) {
            *text = names.shorten(text);
            fs::write(folder.join(file), &*text).map_err(|error| format!("{file}: {error}"))?;
        }
    }
    check(&uses, &texts)?;
    fs::write(out.join("shaders.names"), names.table()).map_err(|error| error.to_string())
}

// Parses and validates each module of the renderer, and the forms of the shape
// shader that it puts together at run time.
fn check(uses: &[ShaderUse], texts: &BTreeMap<&str, String>) -> Result<(), String> {
    let modules = uses.iter().filter(|found| found.whole).map(|found| {
        let files = found.files.iter().map(|file| texts[file.as_str()].as_str());
        (found.files.join(" + "), files.collect::<String>())
    });
    let storage = with_storage_tables(&texts["shape.wgsl"]);
    let filling = [&storage, &texts["arc_trig_fill.wgsl"]]
        .map(String::as_str)
        .concat();
    let forms = [("storage shapes", storage), ("filling shapes", filling)];
    for (name, wgsl) in modules.chain(forms.map(|(name, wgsl)| (name.to_owned(), wgsl))) {
        check_wgsl(&wgsl).map_err(|error| format!("{name} with short names: {error}"))?;
    }
    Ok(())
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

// The files of one `..._wgsl!` or `..._hash!` in the crate's code.
struct ShaderUse {
    files: Vec<String>,
    // The renderer alone builds modules of them.
    renderer: bool,
    // They are a whole module.
    whole: bool,
}

// Every use of a shader file in the code under `folder`.
fn shader_uses(folder: &Path) -> Result<Vec<ShaderUse>, String> {
    let mut uses = Vec::new();
    let entries = fs::read_dir(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.is_dir() {
            uses.extend(shader_uses(&path)?);
            continue;
        }
        let code = read(&path)?;
        let mut rest = code.as_str();
        while let Some((before, after)) = rest.split_once("!(") {
            rest = after;
            let name = before
                .rsplit(|at: char| !at.is_ascii_alphanumeric() && at != '_')
                .next()
                .unwrap_or_default();
            let arguments = after.split_once(')').map_or("", |(text, _)| text);
            let files: Vec<String> = arguments
                .split('"')
                .skip(1)
                .step_by(2)
                .filter(|file| file.ends_with(".wgsl"))
                .map(ToOwned::to_owned)
                .collect();
            if !files.is_empty() {
                uses.push(ShaderUse {
                    files,
                    renderer: name.starts_with("fixed_"),
                    whole: name.starts_with("fixed_module_"),
                });
            }
        }
    }
    Ok(uses)
}
