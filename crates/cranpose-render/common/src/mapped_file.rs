//! Files mapped into memory.

use std::{fs::File, io};

// The contents of `file`, mapped for the life of the process. The system reads
// a page of it when something reads that page.
#[cfg(not(any(target_family = "wasm", target_os = "espidf", target_os = "zkvm")))]
#[expect(unsafe_code, reason = "maps a file into memory")]
pub(crate) fn map_for_good(file: &File) -> io::Result<&'static [u8]> {
    // SAFETY: the bytes change only when somebody writes the file in place.
    // The one caller maps files that this process may not write, and a system
    // puts a new font file in place of an old one, which stays mapped.
    let mapped = unsafe { memmap2::Mmap::map(file) }?;
    Ok(Box::leak(Box::new(mapped)))
}

#[cfg(any(target_family = "wasm", target_os = "espidf", target_os = "zkvm"))]
pub(crate) fn map_for_good(_file: &File) -> io::Result<&'static [u8]> {
    Err(io::ErrorKind::Unsupported.into())
}
