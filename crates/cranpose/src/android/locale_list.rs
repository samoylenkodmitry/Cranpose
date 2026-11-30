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
mod tests {
    use super::merge_language_tags;

    #[test]
    fn merge_keeps_context_override_first_and_appends_missing_system_languages() {
        let merged = merge_language_tags(["en-US", "en-US,ru-RU,de-DE", "en-US,ru-RU"]);
        assert_eq!(merged, vec!["en-US", "ru-RU", "de-DE"]);
    }

    #[test]
    fn merge_trims_and_ignores_empty_sources() {
        let merged = merge_language_tags(["", " , ", " en-US , ru-RU ", "ru-RU,uk-UA"]);
        assert_eq!(merged, vec!["en-US", "ru-RU", "uk-UA"]);
    }
}
