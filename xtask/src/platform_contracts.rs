use std::path::Path;

use crate::{android_contracts, docs_contracts, workflow_contracts};

pub(crate) fn check(root: &Path) -> Result<(), String> {
    let mut problems = workflow_contracts::problems(root)?;
    problems.extend(android_contracts::problems(root)?);
    problems.extend(docs_contracts::problems(root)?);
    if problems.is_empty() {
        println!(
            "platform-contracts: the workflows, the Android sources and the documented examples \
             keep their contracts"
        );
        return Ok(());
    }
    Err(format!("platform-contracts:\n  {}", problems.join("\n  ")))
}

pub(crate) fn print_usage() {
    eprintln!(
        "usage: cargo xtask platform-contracts\n\
         \n\
         Parses the workflows under .github/workflows and the Android manifests, and\n\
         reads the Java bridges, for the rules that each guard a past failure.\n\
         Compares each example of docs/services.md with the file that a test drives."
    );
}
