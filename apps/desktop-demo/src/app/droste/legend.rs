// The slab over the frame with words a person can type over.

use cranpose_foundation::text::{InputTransformation, TextFieldLineLimits, TextFieldState};
use cranpose_ui::{
    composable, measure_text_with_options,
    text::{AnnotatedString, TextLayoutOptions},
    BasicTextFieldOptions, BasicTextFieldWithOptions, FocusRequester, Modifier, TextStyle,
};

use super::{
    gallery::Gallery,
    lettering::{lettering, COBALT},
    plan::WallPlan,
    slab::{Lines, Slab, SlabKind},
};

pub(super) const FIRST_WORDS: &str = "Type over me. Every copy changes.";

// Leaves out a letter for which the words on a slab `width` wide would take
// more than `lines`.
fn no_longer_than(lines: usize, width: f32, style: TextStyle) -> InputTransformation {
    InputTransformation::new(move |before, words| {
        let taken = measure_text_with_options(
            &AnnotatedString::from(words.text()),
            &style,
            TextLayoutOptions::default(),
            Some(width),
        )
        .line_count;
        if taken > lines && words.len() >= before.text.len() {
            words.reset_to(before);
        }
    })
}

#[composable(no_skip)]
pub(super) fn Legend(
    plan: WallPlan,
    words: TextFieldState,
    keys: &FocusRequester,
    gallery: Gallery,
) {
    let keys = keys.clone();
    Slab(SlabKind::Legend, plan, gallery, move || {
        let width = plan.legend.width - plan.tile;
        let (style, line_limits, input_transformation) = match SlabKind::Legend.lines(&plan) {
            Lines::One => (
                lettering(plan.tile * 0.37, COBALT),
                TextFieldLineLimits::SingleLine,
                None,
            ),
            Lines::Two => {
                let style = lettering(plan.tile * 0.46, COBALT);
                let limits = TextFieldLineLimits::MultiLine {
                    min_lines: 2,
                    max_lines: 2,
                };
                let short = no_longer_than(2, width, style.clone());
                (style, limits, Some(short))
            }
        };
        BasicTextFieldWithOptions(
            words,
            Modifier::empty()
                .width(width)
                .focus_requester(&keys)
                .content_description("Text on the wall"),
            BasicTextFieldOptions {
                text_style: style,
                cursor_color: COBALT,
                line_limits,
                // The opening gives the legend the keys, and a phone keeps its
                // keyboard shut until a person taps the words.
                show_keyboard_on_focus: false,
                input_transformation,
                ..BasicTextFieldOptions::default()
            },
        );
    });
}
