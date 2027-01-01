//! Moves the branches that a page's first screen does not run out of the
//! functions that it runs, in two steps around a recording:
//!
//! `cranpose-first-screen-code mark MODULE MARKED` writes MARKED, a copy of
//! MODULE that records which of its code runs.
//!
//! `cranpose-first-screen-code move MODULE MARKS` moves the branches of MODULE
//! that MARKS, the recorded memory of the copy, does not name. Without marks
//! of this very module MODULE stays as it is.
//!
//! `cranpose-first-screen-code order MODULE` puts the functions of MODULE that
//! are alike next to each other, so it compresses better. A release build
//! can use `order --strip-names MODULE` to omit debug names from the download.
//!
//! `cranpose-first-screen-code early [--per-build] [--cpu CPU_MODULE] DOCUMENT
//! MODULE [LINKS [PIPELINES]]` makes the page DOCUMENT ask for MODULE, a file in
//! its folder, while the browser still reads it. On WebGL it asks for LINKS too,
//! the programs of its first screen, and in a first start on WebGPU for
//! PIPELINES, where the build wrote those files. A document that may load
//! another module stays as it is. `--cpu` names the second module of a page that
//! draws with it where the browser has no GPU. `--per-build` says that each build
//! gives its files other names, so the browser takes its copy without a question.

#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a command-line tool prints its result"
)]

use std::{fs, io, path::Path, process::ExitCode, time::Instant};

use cranpose_first_screen_code::{
    Error, FileNames, FirstScreenFiles, Moved, PageModules, mark_blocks, move_branches,
    order_for_download, order_functions, request_early,
};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let done = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["mark", module, marked] => mark(module, marked),
        ["move", module, marks] => move_unrun(module, marks),
        ["order", module] => order(module, order_functions),
        ["order", "--strip-names", module] => order(module, order_for_download),
        ["early", ref page @ ..] => match Page::from_arguments(page) {
            Some(page) => early(&page),
            None => return usage(),
        },
        _ => return usage(),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cranpose-first-screen-code: {error}");
            ExitCode::FAILURE
        }
    }
}

fn usage() -> ExitCode {
    eprintln!(
        "usage: cranpose-first-screen-code mark MODULE MARKED | move MODULE MARKS | order [--strip-names] MODULE | early [--per-build] [--cpu CPU_MODULE] DOCUMENT MODULE [LINKS [PIPELINES]]"
    );
    ExitCode::from(2)
}

type Done = Result<(), String>;

struct Page<'a> {
    document: &'a str,
    module: &'a str,
    cpu_module: Option<&'a str>,
    links: Option<&'a str>,
    pipelines: Option<&'a str>,
    names: FileNames,
}

impl<'a> Page<'a> {
    fn from_arguments(arguments: &[&'a str]) -> Option<Self> {
        match *arguments {
            ["--per-build", ref rest @ ..] => Some(Self {
                names: FileNames::PerBuild,
                ..Self::from_arguments(rest)?
            }),
            ["--cpu", module, ref rest @ ..] => Some(Self {
                cpu_module: Some(module),
                ..Self::from_arguments(rest)?
            }),
            [document, module, ref files @ ..] if files.len() <= 2 => Some(Self {
                document,
                module,
                cpu_module: None,
                links: files.first().copied(),
                pipelines: files.get(1).copied(),
                names: FileNames::Fixed,
            }),
            _ => None,
        }
    }
}

fn named<T>(path: &str, done: io::Result<T>) -> Result<T, String> {
    done.map_err(|error| format!("{path}: {error}"))
}

fn mark(module: &str, marked: &str) -> Done {
    let wasm = named(module, fs::read(module))?;
    let copy = mark_blocks(&wasm).map_err(|error| format!("{module}: {error}"))?;
    named(marked, fs::write(marked, copy))
}

fn move_unrun(module: &str, marks: &str) -> Done {
    let wasm = named(module, fs::read(module))?;
    let recorded = match fs::read(marks) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            println!("{module} stays as it is: no marks at {marks}");
            return Ok(());
        }
        recorded => named(marks, recorded)?,
    };
    match move_branches(&wasm, &recorded) {
        Ok(Moved {
            wasm: moved,
            branches,
            bytes,
        }) => {
            named(module, fs::write(module, &moved))?;
            println!(
                "{module}: moved {branches} branches, {bytes} bytes; {} -> {} bytes",
                wasm.len(),
                moved.len()
            );
            Ok(())
        }
        Err(error @ (Error::CodeOffsets(_) | Error::OtherModule)) => {
            println!("{module} stays as it is: {error}");
            Ok(())
        }
        Err(error) => Err(format!("{module}: {error}")),
    }
}

fn order(module: &str, arrange: fn(&[u8]) -> Result<Vec<u8>, Error>) -> Done {
    let start = Instant::now();
    match arrange(&named(module, fs::read(module))?) {
        Ok(ordered) => {
            named(module, fs::write(module, ordered))?;
            let took = start.elapsed().as_secs_f32();
            println!("{module}: put functions that are alike together in {took:.1} s");
            Ok(())
        }
        Err(error @ Error::CodeOffsets(_)) => {
            println!("{module} stays as it is: {error}");
            Ok(())
        }
        Err(error) => Err(format!("{module}: {error}")),
    }
}

fn early(page: &Page<'_>) -> Done {
    let document = page.document;
    let folder = Path::new(document)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let from_page = |file: &str| {
        let path = Path::new(file)
            .strip_prefix(folder)
            .map_err(|_| format!("{file} is not in the folder of {document}"))?;
        Ok::<_, String>(path.to_string_lossy().replace('\\', "/"))
    };
    let module = from_page(page.module)?;
    let cpu_module = page.cpu_module.map(from_page).transpose()?;
    let written = |file: Option<&str>| {
        file.filter(|file| Path::new(file).is_file())
            .map(from_page)
            .transpose()
    };
    let (links, pipelines) = (written(page.links)?, written(page.pipelines)?);
    let modules = PageModules {
        gpu: &module,
        cpu: cpu_module.as_deref(),
        names: page.names,
    };
    let files = FirstScreenFiles {
        programs: links.as_deref(),
        pipelines: pipelines.as_deref(),
    };
    let text = named(document, fs::read_to_string(document))?;
    match request_early(&text, modules, files) {
        Ok(asks) => {
            named(document, fs::write(document, asks))?;
            let files = [Some(module), cpu_module, links, pipelines];
            let files = files.into_iter().flatten();
            let files = files.collect::<Vec<_>>().join(" and ");
            println!("{document}: asks for {files} while the browser reads it");
            Ok(())
        }
        Err(error) => {
            println!("{document} stays as it is: {error}");
            Ok(())
        }
    }
}
