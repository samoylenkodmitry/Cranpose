use std::{
    env, fs,
    io::Write,
    net::TcpListener,
    path::PathBuf,
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use proc_macro2::Span;
use quote::ToTokens;
use syn::{Expr, ExprLit, File, Lit, visit::Visit};

struct Literals<'a> {
    file: &'a str,
    found: &'a mut Vec<(String, String)>,
}

impl Visit<'_> for Literals<'_> {
    fn visit_expr(&mut self, expr: &Expr) {
        if let Expr::Lit(ExprLit { lit, .. }) = expr
            && matches!(
                lit,
                Lit::Str(_) | Lit::Bool(_) | Lit::Char(_) | Lit::Int(_) | Lit::Float(_)
            )
        {
            let LineColumn { line, column } = span_position(lit.span());
            let key = format!("{}:{}:{}", self.file, line, column);
            let text = match lit {
                Lit::Str(value) => value.value(),
                other => other.to_token_stream().to_string(),
            };
            self.found.push((key, text));
        }
        syn::visit::visit_expr(self, expr);
    }
}

struct LineColumn {
    line: usize,
    column: usize,
}

fn span_position(span: Span) -> LineColumn {
    let start = span.start();
    LineColumn {
        line: start.line,
        column: start.column,
    }
}

fn literals(file: &str) -> std::io::Result<Vec<(String, String)>> {
    let source = fs::read_to_string(file)?;
    let parsed: File = syn::parse_file(&source)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string()))?;
    let mut found = Vec::new();
    Literals {
        file,
        found: &mut found,
    }
    .visit_file(&parsed);
    Ok(found)
}

fn send(stream: &Arc<Mutex<Option<std::net::TcpStream>>>, entries: &[(String, String)]) {
    let mut guard = stream.lock().expect("patch stream lock");
    let Some(stream) = guard.as_mut() else {
        return;
    };
    for (key, text) in entries {
        let line = format!("{key}\t{text}\n");
        if stream.write_all(line.as_bytes()).is_err() {
            *guard = None;
            return;
        }
    }
    let _ = stream.flush();
}

#[expect(clippy::print_stderr, reason = "a CLI reports its watch target")]
fn main() -> std::io::Result<()> {
    let mut app = None;
    let mut file = None;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--app" => app = args.next(),
            "--file" => file = args.next(),
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "usage: cranpose-hot --app <binary> --file <source.rs>".to_owned(),
                ));
            }
        }
    }
    let app = app.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "--app is required")
    })?;
    let file = file.ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "--file is required")
    })?;

    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let _child = Command::new(&app)
        .env(cranpose_hot_address_var(), address.to_string())
        .spawn()?;
    let (stream, _) = listener.accept()?;
    let stream = Arc::new(Mutex::new(Some(stream)));

    let path = PathBuf::from(&file);
    let target = path.clone();
    let connected = Arc::clone(&stream);
    let source_name = file.clone();
    let mut watcher: RecommendedWatcher =
        notify::recommended_watcher(move |event: notify::Result<Event>| {
            let Ok(event) = event else {
                return;
            };
            if !matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_)) {
                return;
            }
            if !event.paths.iter().any(|path| path == &target) {
                return;
            }
            if let Ok(entries) = literals(&source_name) {
                send(&connected, &entries);
            }
        })
        .map_err(std::io::Error::other)?;
    watcher
        .watch(&path, RecursiveMode::NonRecursive)
        .map_err(std::io::Error::other)?;

    eprintln!("watching {file}; patch host at {address}");
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn cranpose_hot_address_var() -> &'static str {
    "CRANPOSE_HOT_PATCH_ADDRESS"
}
