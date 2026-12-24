use cranpose_text::HyphenationDictionary;

use crate::render_state::{current_app_context, with_text_service};

/// Hyphenates the text of the active app context that asks for
/// `Hyphens.Auto` in the languages of `dictionaries` and in no other from now
/// on. An app calls it in its root composable with the languages it supports,
/// and holds the patterns of those alone. Panics when no app context is
/// active.
///
/// ```
/// use cranpose_ui::text::{hyphenation_dictionaries, set_hyphenation_dictionaries};
///
/// # cranpose_ui::AppContext::new().enter(|| {
/// set_hyphenation_dictionaries(&[
///     hyphenation_dictionaries::ENGLISH_US,
///     hyphenation_dictionaries::GERMAN_1996,
/// ]);
/// # });
/// ```
pub fn set_hyphenation_dictionaries(dictionaries: &'static [HyphenationDictionary]) {
    if with_text_service(|service| service.hyphenate_in(dictionaries))
        && let Some(context) = current_app_context()
    {
        context.text_changed();
    }
}
