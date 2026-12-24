use cranpose_ui::{
    AppContext, measure_text,
    text::{AdvanceRounding, AnnotatedString, TextMotion, TextUnit},
};

use crate::text_contract::contract_style;

#[test]
fn an_app_that_rounds_static_text_measures_moving_text_as_designed() {
    let context = AppContext::new();
    let mut style = contract_style();
    style.span_style.font_size = TextUnit::Sp(11.0);
    let mut width = |motion| {
        style.paragraph_style.text_motion = motion;
        context.enter(|| measure_text(&AnnotatedString::from("aaaaaaaaaa"), &style).width)
    };

    // A character advances 6.6 pixels.
    assert_eq!(width(None), 66.0);
    context.set_static_text_advances(AdvanceRounding::Glyphs);

    assert_eq!(width(None), 70.0);
    assert_eq!(width(Some(TextMotion::Static)), 70.0);
    assert_eq!(width(Some(TextMotion::Animated)), 66.0);
}
