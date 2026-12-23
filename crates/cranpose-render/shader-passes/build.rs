//! Bakes `SOURCE_KEY`: a hash of every file in `src`, in name order.

use std::{fs, hash::Hasher, io};

fn main() -> io::Result<()> {
    println!("cargo::rerun-if-changed=src");
    let mut files = fs::read_dir("src")?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    files.sort();
    let mut key = std::hash::DefaultHasher::new();
    for file in files {
        key.write(&fs::read(file)?);
    }
    println!("cargo::rustc-env=SHADER_PASSES_SOURCE_KEY={}", key.finish());
    Ok(())
}
