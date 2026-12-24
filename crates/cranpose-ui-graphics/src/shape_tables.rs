// The shape shader for a device whose shaders read storage buffers.
//
// The build script takes this module too. It gives a page's shaders short
// names, and `STORAGE_TABLES` names what it leaves alone.

/// Code of the shape shader that reads its tables from uniform buffers, and
/// what takes its place where they are storage buffers. A function without a
/// replacement goes: the uniform tables hold a placement as words, and a
/// storage table holds whole ones, which its records index.
pub(crate) const STORAGE_TABLES: [(&str, Option<&str>); 5] = [
    ("fn placement_at(index:u32)-> Placement{", None),
    (
        "var<uniform> brush_words:array<vec4<u32>,768>;",
        Some("var<storage, read> brush_words: array<vec4<u32>>;"),
    ),
    (
        "var<uniform> gradient_stop_words:array<vec4<f32>,512>;",
        Some("var<storage, read> gradient_stop_words: array<vec4<f32>>;"),
    ),
    (
        "var<uniform> placement_words:array<vec4<f32>,640>;",
        Some("var<storage, read> placements: array<Placement>;"),
    ),
    (
        "return placement_at(record.placement);",
        Some("return placements[record.placement];"),
    ),
];

/// `shape`, the shape shader, with storage tables.
pub(crate) fn with_storage_tables(shape: &str) -> String {
    STORAGE_TABLES
        .into_iter()
        .fold(shape.to_owned(), |source, (uniform, storage)| {
            assert!(source.contains(uniform), "shape.wgsl must hold `{uniform}`");
            match storage {
                Some(storage) => source.replace(uniform, storage),
                None => without_function(&source, uniform),
            }
        })
}

// `source` without the function that starts with `signature`, through the
// first line after it that closes a function.
fn without_function(source: &str, signature: &str) -> String {
    let cut = source.split_once(signature).and_then(|(before, function)| {
        let (_, after) = function.split_once("\n}\n")?;
        Some([before, after].concat())
    });
    cut.expect("a WGSL function ends in a closing brace on its own line")
}
