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
