// `include_wgsl!`: WGSL files embedded as one string without their comments.

use std::{fs, path::Path};

use proc_macro2::{Span, TokenStream};
use quote::quote;
use syn::{LitStr, Token, parse::Parser, punctuated::Punctuated};

// The files named in `input`, found beside the file at `caller`, stripped
// and joined in order. The block also includes each file's bytes in a
// constant nothing reads, so cargo builds again when a file changes.
pub(crate) fn include_wgsl(input: TokenStream, caller: Option<&Path>) -> syn::Result<TokenStream> {
    let names = Punctuated::<LitStr, Token![,]>::parse_terminated.parse2(input)?;
    if names.is_empty() {
        return Err(syn::Error::new(
            Span::call_site(),
            "expected the paths of one or more WGSL files",
        ));
    }
    let directory = caller.and_then(Path::parent).ok_or_else(|| {
        syn::Error::new(
            Span::call_site(),
            "the calling file is not on the local file system",
        )
    })?;
    let mut text = String::new();
    let mut tracked = Vec::with_capacity(names.len());
    for name in &names {
        let error = |message: String| syn::Error::new(name.span(), message);
        let file = fs::canonicalize(directory.join(name.value()))
            .map_err(|failure| error(format!("{}: {failure}", name.value())))?;
        let source = fs::read_to_string(&file)
            .map_err(|failure| error(format!("{}: {failure}", file.display())))?;
        strip_into(&source, &mut text)
            .map_err(|message| error(format!("{}: {message}", name.value())))?;
        tracked.push(file.to_string_lossy().into_owned());
    }
    let record = encode_inventory_record(&text)?;
    let record_len = record.len();
    let record_lit = syn::LitByteStr::new(&record, Span::call_site());
    Ok(quote!({
        #(const _: &[u8] = include_bytes!(#tracked);)*
        #[allow(unexpected_cfgs)]
        const _: () = {
            #[cfg(cranpose_shader_inventory)]
            #[cfg_attr(
                any(
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "watchos",
                    target_os = "tvos"
                ),
                unsafe(link_section = "__DATA,cranpose_wgsl")
            )]
            #[cfg_attr(target_arch = "wasm32", unsafe(link_section = "cranpose_wgsl"))]
            // PE/COFF linked executables cap section names at 8 bytes.
            #[cfg_attr(
                any(target_os = "windows", target_os = "uefi"),
                unsafe(link_section = ".cpwgsl")
            )]
            #[cfg_attr(
                not(any(
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "watchos",
                    target_os = "tvos",
                    target_os = "windows",
                    target_os = "uefi",
                    target_arch = "wasm32"
                )),
                unsafe(link_section = ".cranpose_wgsl")
            )]
            #[used]
            static _CRANPOSE_WGSL_RECORD: [u8; #record_len] = *#record_lit;
        };
        #text
    }))
}

fn encode_inventory_record(text: &str) -> syn::Result<Vec<u8>> {
    const MAGIC: &[u8; 8] = b"CPWGSL01";
    const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

    let bytes = text.as_bytes();
    let len = u32::try_from(bytes.len()).map_err(|_| {
        syn::Error::new(
            Span::call_site(),
            "included WGSL exceeds 4 GiB inventory record limit",
        )
    })?;
    let hash = bytes.iter().fold(FNV_OFFSET_BASIS, |acc, &byte| {
        (acc ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
    });
    let mut record = Vec::with_capacity(MAGIC.len() + 8 + 4 + bytes.len());
    record.extend_from_slice(MAGIC);
    record.extend_from_slice(&hash.to_le_bytes());
    record.extend_from_slice(&len.to_le_bytes());
    record.extend_from_slice(bytes);
    Ok(record)
}

// Appends `source` without its comments or the whitespace round each line,
// one line for each of its lines, so a compiler's line numbers still point
// into a file included alone. WGSL has no string literals, so `//` always
// opens a comment.
fn strip_into(source: &str, text: &mut String) -> Result<(), &'static str> {
    if source.contains("/*") {
        return Err("block comments are not stripped; use `//`");
    }
    for line in source.lines() {
        let code = line.split_once("//").map_or(line, |(code, _)| code);
        text.push_str(code.trim());
        text.push('\n');
    }
    Ok(())
}
