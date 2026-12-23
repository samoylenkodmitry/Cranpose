use std::{fs, hash::Hasher, io, path::Path};

fn main() -> io::Result<()> {
    let mut key = std::hash::DefaultHasher::new();
    hash_sources(Path::new("src"), &mut key)?;
    println!("cargo::rustc-env=NAGA_SOURCE_KEY={}", key.finish());

    cfg_aliases::cfg_aliases! {
        dot_out: { feature = "dot-out" },
        glsl_out: { feature = "glsl-out" },
        hlsl_out: { any(feature = "hlsl-out", all(target_os = "windows", feature = "hlsl-out-if-target-windows")) },
        msl_out: { any(feature = "msl-out", all(target_vendor = "apple", feature = "msl-out-if-target-apple")) },
        spv_out: { feature = "spv-out" },
        wgsl_out: { feature = "wgsl-out" },
        std: { any(test, feature = "stderr", feature = "fs", feature = "arbitrary") },
        no_std: { not(std) },
    }
    Ok(())
}

// Hashes the text of every file under `folder`, in name order.
fn hash_sources(folder: &Path, key: &mut impl Hasher) -> io::Result<()> {
    let mut paths = fs::read_dir(folder)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    for path in paths {
        if path.is_dir() {
            hash_sources(&path, key)?;
        } else {
            key.write(&fs::read(&path)?);
        }
    }
    Ok(())
}
