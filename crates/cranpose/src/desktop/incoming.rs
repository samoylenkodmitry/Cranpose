use std::path::PathBuf;

use cranpose_services::{IncomingContent, publish_incoming_content, publish_opened_link};

/// Publishes the documents and the link that the command line names: what
/// Windows and Linux pass to an application that opens a file or a URL in one
/// of its schemes.
pub(crate) fn publish_launch_arguments() {
    for item in launch_items(std::env::args().skip(1)) {
        match item {
            LaunchItem::Document(path) => {
                publish_incoming_content(IncomingContent::from_file(&path));
            }
            LaunchItem::Link(link) => publish_opened_link(link),
        }
    }
}

#[derive(Debug, PartialEq)]
enum LaunchItem {
    Document(PathBuf),
    Link(String),
}

fn launch_items<I>(arguments: I) -> Vec<LaunchItem>
where
    I: IntoIterator<Item = String>,
{
    arguments
        .into_iter()
        .filter(|argument| !argument.starts_with('-'))
        .filter_map(|argument| {
            let path = PathBuf::from(&argument);
            if path.is_file() {
                Some(LaunchItem::Document(path))
            } else {
                is_link(&argument).then_some(LaunchItem::Link(argument))
            }
        })
        .collect()
}

/// Whether `argument` is a URL in a scheme, `myapp://item/7` or `myapp:item`.
/// A scheme takes two characters at least, so `C:\file` is no link.
fn is_link(argument: &str) -> bool {
    let Some((scheme, _)) = argument.split_once(':') else {
        return false;
    };
    valid_scheme(scheme)
}

pub(super) fn valid_scheme(scheme: &str) -> bool {
    scheme.len() >= 2
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
}

#[cfg(test)]
#[path = "tests/incoming_tests.rs"]
mod tests;
