use std::{fs, path::Path};

// A page and the file whose code it shows. A test drives the file.
const SHOWN: [(&str, &str); 1] = [(
    "docs/services.md",
    "crates/cranpose/examples/clip_preview/preview.rs",
)];

pub(crate) fn problems(root: &Path) -> Result<Vec<String>, String> {
    let read = |name: &str| {
        fs::read_to_string(root.join(name)).map_err(|error| format!("cannot read {name}: {error}"))
    };
    let mut problems = Vec::new();
    for (page, example) in SHOWN {
        let block = format!("```rust\n{}```\n", read(example)?);
        if !read(page)?.contains(&block) {
            problems.push(format!("{page} shows other code than {example}"));
        }
    }
    Ok(problems)
}
