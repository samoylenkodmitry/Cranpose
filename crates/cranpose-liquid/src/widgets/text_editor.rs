use cranpose_foundation::{
    lazy::{LazyListScope, rememberLazyListState},
    text::TextFieldState,
};
use cranpose_macros::composable;
use cranpose_ui::{
    Modifier,
    text::TextUnit,
    widgets::{
        BasicTextFieldOptions, BasicTextFieldWithOptions, BoxWithConstraints,
        BoxWithConstraintsScope, CaretHandle, LazyColumn, LazyColumnSpec,
    },
};
use cranpose_ui_graphics::Brush;

use crate::theme::{liquid_colors, liquid_typography};

// The iOS 27 text editor, measured on the simulator at 3x: the system
// background with square corners, and body text 5 points in from the sides and
// 8 from the top. Its lines stand 22 points apart at 17 points.
const PADDING_X: f32 = 5.0;
const PADDING_Y: f32 = 8.0;
const LINE_HEIGHT: TextUnit = TextUnit::Em(22.0 / 17.0);

/// A field for text of many lines on the system background. `state` holds the
/// text and `label` names the field for readers. It takes the size of
/// `modifier`. Text that is taller scrolls under it and keeps the caret in
/// view.
///
/// UIKit's `UITextView` and SwiftUI's `TextEditor`.
#[composable]
pub fn LiquidTextEditor(modifier: Modifier, state: TextFieldState, label: &str) {
    let colors = liquid_colors();
    let fill = colors.system_background;
    let mut text_style = liquid_typography().body;
    text_style.span_style.color = Some(colors.label);
    text_style.paragraph_style.line_height = LINE_HEIGHT;
    let options = BasicTextFieldOptions {
        text_style,
        cursor_color: colors.accent,
        caret_handle: CaretHandle::Hidden,
        ..BasicTextFieldOptions::default()
    };
    let label = label.to_owned();
    let list = rememberLazyListState();
    BoxWithConstraints(
        modifier.draw_behind(move |scope| scope.draw_rect(Brush::solid(fill))),
        move |scope| {
            // The field takes taps over the whole height, also with one line.
            let height = Some(scope.constraints().max_height)
                .filter(|height| height.is_finite())
                .unwrap_or(0.0);
            let (options, label) = (options.clone(), label.clone());
            LazyColumn(
                Modifier::empty().fill_max_width(),
                list,
                LazyColumnSpec::default(),
                move |scope| {
                    scope.item(move || {
                        BasicTextFieldWithOptions(
                            state,
                            Modifier::empty()
                                .fill_max_width()
                                .height_in(height, f32::INFINITY)
                                .padding_symmetric(PADDING_X, PADDING_Y)
                                .content_description(label.clone()),
                            options.clone(),
                        );
                    });
                },
            );
        },
    );
}
