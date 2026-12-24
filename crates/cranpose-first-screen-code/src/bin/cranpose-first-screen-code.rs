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
//! are alike next to each other, so it compresses better.
//!
//! `cranpose-first-screen-code early DOCUMENT MODULE` makes the page DOCUMENT ask
//! for MODULE, a file in its folder, while the browser still reads it. A document
//! that may load another module stays as it is.

#![allow(
    clippy::print_stderr,
    clippy::print_stdout,
    reason = "a command-line tool prints its result"
)]

use std::{fs, io, path::Path, process::ExitCode, time::Instant};

use cranpose_first_screen_code::{
    Error, Moved, mark_blocks, move_branches, order_functions, request_early,
};

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let done = match arguments.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["mark", module, marked] => mark(module, marked),
        ["move", module, marks] => move_unrun(module, marks),
        ["order", module] => order(module),
        ["early", document, module] => early(document, module),
        _ => {
            eprintln!(
                "usage: cranpose-first-screen-code mark MODULE MARKED | move MODULE MARKS | order MODULE | early DOCUMENT MODULE"
            );
            return ExitCode::from(2);
        }
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cranpose-first-screen-code: {error}");
            ExitCode::FAILURE
        }
    }
}

type Done = Result<(), String>;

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

fn order(module: &str) -> Done {
    let start = Instant::now();
    match order_functions(&named(module, fs::read(module))?) {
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

fn early(document: &str, module: &str) -> Done {
    let folder = Path::new(document)
        .parent()
        .unwrap_or_else(|| Path::new(""));
    let from_page = Path::new(module)
        .strip_prefix(folder)
        .map_err(|_| format!("{module} is not in the folder of {document}"))?
        .to_string_lossy()
        .replace('\\', "/");
    let page = named(document, fs::read_to_string(document))?;
    match request_early(&page, &from_page) {
        Ok(asks) => {
            named(document, fs::write(document, asks))?;
            println!("{document}: asks for {from_page} while the browser reads it");
            Ok(())
        }
        Err(error) => {
            println!("{document} stays as it is: {error}");
            Ok(())
        }
    }
}
