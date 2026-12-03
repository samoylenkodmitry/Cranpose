// Merges comma-separated BCP 47 language tag lists reported by Android's
// `LocaleList.toLanguageTags()` sources without duplicating tags.

// Combines comma-separated BCP 47 language tag lists in priority order,
// trimming whitespace, dropping empty items and keeping the first occurrence
// of each tag.
pub(crate) fn merge_language_tags<'a>(sources: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut tags = Vec::new();
    for list in sources {
        for raw in list.split(',') {
            let tag = raw.trim();
            if !tag.is_empty() && !tags.iter().any(|existing| existing == tag) {
                tags.push(tag.to_owned());
            }
        }
    }
    tags
}

#[cfg(test)]
#[path = "tests/locale_list_tests.rs"]
mod tests;
