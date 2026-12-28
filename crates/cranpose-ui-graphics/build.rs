//! Writes every `.wgsl` file in `shaders/` to `OUT_DIR/shaders` without its
//! comments or the whitespace around each line, keeping every line so a
//! compiler's line numbers still point into the source file. Bakes
//! `framework_shaders::SOURCES_KEY`: FNV-1a over the name and stripped text
//! of each file, in name order, so it changes when a shader's code does and
//! with nothing else.
//!
//! A release build of a page gives the renderer's own modules short names
//! (`page_names`).

#![allow(
    clippy::disallowed_methods,
    reason = "a build script reads cargo's environment"
)]

use std::{env, ffi::OsStr, fs, io, path::Path};

#[cfg(feature = "web-gpu-shaders")]
#[path = "build_support/page_names.rs"]
mod page_names;
#[cfg(feature = "web-gpu-shaders")]
#[path = "src/shape_tables.rs"]
mod shape_tables;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Folds `bytes` and their length, so adjacent fields cannot trade bytes.
fn fold(hash: u64, bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .chain(&(bytes.len() as u64).to_le_bytes())
        .fold(hash, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
        })
}

fn is_binary_arith(ch: char) -> bool {
    matches!(ch, '*' | '/' | '+' | '-')
}

fn is_wgsl_punct(ch: char) -> bool {
    matches!(
        ch,
        ',' | ';' | ':' | '{' | '}' | '(' | ')' | '=' | '&' | '|' | '!'
    )
}

fn is_wgsl_op(ch: char) -> bool {
    matches!(
        ch,
        '+' | '-' | '*' | '/' | '=' | '<' | '>' | '!' | '&' | '|'
    )
}

fn compact_line(line: &str, out: &mut String) {
    let skip_punct = line.starts_with("override ");
    let chars: Vec<char> = line.chars().collect();
    let mut prev = None;
    let mut rest = chars.as_slice();
    while let Some((&ch, tail)) = rest.split_first() {
        if prev.is_some_and(|p| !is_binary_arith(p))
            && ch == ' '
            && let [op, ' ', next, after @ ..] = tail
            && is_binary_arith(*op)
            && !is_binary_arith(*next)
        {
            out.push(*op);
            out.push(*next);
            prev = Some(*next);
            rest = after;
            continue;
        }
        if !skip_punct
            && ch == ' '
            && let (Some(p), Some(&next)) = (prev, tail.first())
            && (is_wgsl_punct(p) || is_wgsl_punct(next))
            && !(is_wgsl_op(p) && is_wgsl_op(next))
        {
            rest = tail;
            continue;
        }
        out.push(ch);
        prev = Some(ch);
        rest = tail;
    }
}

/// `text` without comments or removable spaces around operators and
/// delimiters. Override lines keep their spacing intact.
fn strip(name: &OsStr, text: &str) -> io::Result<String> {
    if text.contains("/*") {
        return Err(io::Error::other(format!(
            "{}: block comments are not stripped; use `//`",
            name.display()
        )));
    }
    let mut stripped = String::with_capacity(text.len());
    for line in text.lines() {
        let code = line.find("//").map_or(line, |at| &line[..at]);
        compact_line(code.trim(), &mut stripped);
        stripped.push('\n');
    }
    Ok(stripped)
}

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=shaders");
    let dir = Path::new("shaders");
    let mut names = fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.retain(|name| Path::new(name).extension() == Some(OsStr::new("wgsl")));
    names.sort_unstable();
    let out = env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("OUT_DIR unset"))?;
    let out = Path::new(&out);
    fs::create_dir_all(out.join("shaders"))?;
    let key = names.iter().try_fold(FNV_OFFSET, |key, name| {
        let stripped = strip(name, &fs::read_to_string(dir.join(name))?)?;
        fs::write(out.join("shaders").join(name), &stripped)?;
        io::Result::Ok(fold(
            fold(key, name.as_encoded_bytes()),
            stripped.as_bytes(),
        ))
    })?;
    fs::write(out.join("framework_shaders_key.rs"), format!("{key:#018x}"))?;
    #[cfg(feature = "web-gpu-shaders")]
    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("wasm32") {
        write_wasm_gl_templates(out)?;
        if env::var("PROFILE").as_deref() == Ok("release") {
            page_names::shorten(out).map_err(io::Error::other)?;
        }
    }
    Ok(())
}

#[cfg(feature = "web-gpu-shaders")]
fn write_wasm_gl_templates(out: &Path) -> io::Result<()> {
    let shaders_dir = out.join("shaders");
    let prelude = fs::read_to_string(shaders_dir.join("runtime_shader_prelude.wgsl"))?;
    let glass_files = ["glass_geometry.wgsl", "liquid_glass.wgsl"];
    let glass = glass_files
        .iter()
        .map(|name| fs::read_to_string(shaders_dir.join(name)))
        .collect::<io::Result<Vec<_>>>()?;
    let glass: Vec<&str> = glass.iter().map(String::as_str).collect();
    let marked =
        cranpose_gl_templates::wgsl_with_lines(&prelude, &glass).map_err(io::Error::other)?;
    for (name, text) in glass_files.iter().zip(marked) {
        fs::write(shaders_dir.join(name), text)?;
    }
    let assemble = |parts: &[&str]| -> io::Result<String> {
        let mut combined = prelude.clone();
        for part in parts {
            combined.push_str(&fs::read_to_string(shaders_dir.join(part))?);
        }
        Ok(combined)
    };
    let liquid_glass = assemble(&glass_files)?;
    let gradient_blur = assemble(&["gradient_blur.wgsl"])?;
    let gradient_cut_mask = assemble(&["runtime_shader_region.wgsl", "gradient_cut_mask.wgsl"])?;
    let rounded_alpha_mask = assemble(&["runtime_shader_region.wgsl", "rounded_alpha_mask.wgsl"])?;
    let gradient_fade_dst_out =
        assemble(&["runtime_shader_region.wgsl", "gradient_fade_dst_out.wgsl"])?;
    let vibrancy = assemble(&[
        "runtime_shader_region.wgsl",
        "glass_geometry.wgsl",
        "liquid_vibrancy.wgsl",
    ])?;
    let text_brush = assemble(&["runtime_shader_region.wgsl", "gpu_text_brush_effect.wgsl"])?;
    let modules = [
        ("LIQUID_GLASS", liquid_glass.as_str()),
        ("LIQUID_VIBRANCY", vibrancy.as_str()),
        ("GRADIENT_BLUR", gradient_blur.as_str()),
        ("GRADIENT_CUT_MASK", gradient_cut_mask.as_str()),
        ("ROUNDED_ALPHA_MASK", rounded_alpha_mask.as_str()),
        ("GRADIENT_FADE_DST_OUT", gradient_fade_dst_out.as_str()),
        ("GPU_TEXT_BRUSH_EFFECT", text_brush.as_str()),
    ];
    cranpose_gl_templates::write_wasm_graphics_templates("ui_graphics_gl_templates.rs", &modules)
        .map_err(io::Error::other)
}
